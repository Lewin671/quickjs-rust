//! Pins the hot code layout of the `qjs` binary on macOS and Linux ELF.
//!
//! On macOS, the target's order file lists the functions execution spends its
//! time in, hottest first (`python3 -m tools.benchmark.order_file` and
//! `python3 -m tools.benchmark.layout_pin`). Placing them first and in a fixed
//! order keeps their addresses stable when unrelated code changes, which
//! otherwise moves some benchmarks' cycles by several percent with identical
//! instruction counts. Symbols the list names but the binary lacks are ignored
//! by the linker, so a stale list only loses precision. x86_64 uses its own
//! symbol list; the default keeps the arm64 layout.
//!
//! On Linux ELF, `hot-sections-elf.ld` (`INSERT BEFORE .text`) merges the
//! `.qjs_hot.*` input sections emitted by `qjs-runtime` into a 4 KiB-aligned
//! `.text.qjs_hot` section ahead of `.text` (and ahead of `.text.unlikely.*`),
//! making hot-loop fetch-window alignment immune to unrelated edits and
//! crate-metadata hash shifts.

use std::env;
use std::path::PathBuf;

fn main() {
    let manifest_dir =
        PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("cargo sets the manifest dir"));
    let filename = if env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("x86_64") {
        "hot-functions-x86_64.order"
    } else {
        "hot-functions.order"
    };
    let order = manifest_dir.join(filename);
    println!("cargo:rerun-if-changed={}", order.display());
    match env::var("CARGO_CFG_TARGET_OS").as_deref() {
        Ok("macos") => {
            // Reserve a 16 MiB main-thread stack in LC_MAIN so the CLI can run
            // directly on the main thread without spawning a worker thread
            // while still fitting the 12 MiB JS stack budget even under lower
            // `ulimit -s` limits.
            println!("cargo:rustc-link-arg-bin=qjs=-Wl,-stack_size,0x1000000");
            if order.is_file() {
                if env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("x86_64") {
                    // ld can move __text's start when the order changes. Page alignment
                    // makes the pin's starting offset independent of the previous link.
                    println!("cargo:rustc-link-arg-bin=qjs=-Wl,-sectalign,__TEXT,__text,1000");
                }
                println!(
                    "cargo:rustc-link-arg-bin=qjs=-Wl,-order_file,{}",
                    order.display()
                );
            }
        }
        Ok("linux") => {
            let elf_script = manifest_dir.join("hot-sections-elf.ld");
            println!("cargo:rerun-if-changed={}", elf_script.display());
            if elf_script.is_file() {
                println!(
                    "cargo:rustc-link-arg-bin=qjs=-Wl,-T,{}",
                    elf_script.display()
                );
            }
        }
        _ => {}
    }
}
