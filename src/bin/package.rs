//! Packages the release build as a `.clap` plugin file.
//!
//! Cargo always emits the plugin library with its native extension (`ducky.dll` on
//! Windows, `libducky.so` on Linux, `libducky.dylib` on macOS). CLAP hosts scan for the
//! `.clap` extension, so this copies the built library to `Ducky.clap` next to the build
//! output, i.e. always in the target directory (`target/release/Ducky.clap`).
//!
//! Run with: `cargo clap` (alias) or `cargo run --release --bin package`.

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let target = env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| manifest.join("target"));

    let lib_name = if cfg!(windows) {
        "ducky.dll"
    } else if cfg!(target_os = "macos") {
        "libducky.dylib"
    } else {
        "libducky.so"
    };

    let cargo = env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
    let status = Command::new(cargo)
        .args(["build", "--release", "--lib"])
        .status()
        .expect("failed to spawn `cargo build --release`");
    assert!(status.success(), "`cargo build --release` failed");

    let lib = target.join("release").join(lib_name);
    assert!(
        lib.exists(),
        "built library not found at {}",
        lib.display()
    );

    let target_out = lib.with_file_name("Ducky.clap");
    fs::copy(&lib, &target_out).expect("failed to write Ducky.clap into the target directory");

    println!("packaged {} -> {}", lib.display(), target_out.display());
}
