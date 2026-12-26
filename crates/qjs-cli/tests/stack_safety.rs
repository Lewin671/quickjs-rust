//! End-to-end CLI startup, exit-code, and 16 MiB stack-overflow checks.

use std::process::Command;

#[test]
fn cli_binary_catches_deep_native_callback_stack_overflow() {
    let output = Command::new(env!("CARGO_BIN_EXE_qjs"))
        .args([
            "--raw",
            "-e",
            "let caught = false; var fn = function () { [1].forEach(fn); }; try { fn(); } catch (e) { caught = e instanceof RangeError; } caught;",
        ])
        .output()
        .expect("qjs runs");
    assert!(output.status.success(), "{output:?}");
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "true");
}

#[test]
fn cli_version_and_help_exit_cleanly_without_eval() {
    let version = Command::new(env!("CARGO_BIN_EXE_qjs"))
        .arg("--version")
        .output()
        .expect("qjs --version runs");
    assert!(version.status.success(), "{version:?}");
    assert!(String::from_utf8_lossy(&version.stdout).contains(env!("CARGO_PKG_VERSION")));

    let help = Command::new(env!("CARGO_BIN_EXE_qjs"))
        .arg("--help")
        .output()
        .expect("qjs --help runs");
    assert!(help.status.success(), "{help:?}");
    assert!(String::from_utf8_lossy(&help.stdout).contains("Usage:"));
}

#[test]
fn cli_one_shot_flushes_print_and_preserves_error_exit_code() {
    let ok = Command::new(env!("CARGO_BIN_EXE_qjs"))
        .args(["--raw", "-e", "print('hello'); 1 + 2;"])
        .output()
        .expect("qjs runs");
    assert!(ok.status.success(), "{ok:?}");
    assert_eq!(String::from_utf8_lossy(&ok.stdout), "hello\n3\n");

    let err = Command::new(env!("CARGO_BIN_EXE_qjs"))
        .args(["-e", "throw new TypeError('boom')"])
        .output()
        .expect("qjs runs");
    assert!(!err.status.success(), "{err:?}");
    assert!(String::from_utf8_lossy(&err.stderr).contains("TypeError: boom"));
}

#[test]
fn cli_boot_arena_handles_startup_and_slab_spillover() {
    let version = Command::new(env!("CARGO_BIN_EXE_qjs"))
        .arg("--version")
        .output()
        .expect("qjs --version runs");
    assert!(version.status.success(), "{version:?}");
    #[cfg(feature = "alloc-counters")]
    assert!(
        String::from_utf8_lossy(&version.stderr).contains("system_page_allocs=0 "),
        "--version should stay inside BOOT_ARENA: {}",
        String::from_utf8_lossy(&version.stderr)
    );

    let empty = Command::new(env!("CARGO_BIN_EXE_qjs"))
        .args(["--raw", "-e", ""])
        .output()
        .expect("qjs empty runs");
    assert!(empty.status.success(), "{empty:?}");
    #[cfg(feature = "alloc-counters")]
    assert!(
        String::from_utf8_lossy(&empty.stderr).contains("system_page_allocs=0 "),
        "empty startup should stay inside BOOT_ARENA: {}",
        String::from_utf8_lossy(&empty.stderr)
    );

    let trivial = Command::new(env!("CARGO_BIN_EXE_qjs"))
        .args(["--raw", "-e", "1 + 2"])
        .output()
        .expect("qjs trivial runs");
    assert!(trivial.status.success(), "{trivial:?}");
    assert_eq!(String::from_utf8_lossy(&trivial.stdout).trim(), "3");
    #[cfg(feature = "alloc-counters")]
    assert!(
        String::from_utf8_lossy(&trivial.stderr).contains("system_page_allocs=0 "),
        "trivial startup should stay inside BOOT_ARENA: {}",
        String::from_utf8_lossy(&trivial.stderr)
    );

    let small_json = Command::new(env!("CARGO_BIN_EXE_qjs"))
        .args(["--raw", "-e", "JSON.parse('{\"a\":1,\"b\":[2,3]}').b[1]"])
        .output()
        .expect("qjs small_json runs");
    assert!(small_json.status.success(), "{small_json:?}");
    assert_eq!(String::from_utf8_lossy(&small_json.stdout).trim(), "3");
    #[cfg(feature = "alloc-counters")]
    assert!(
        String::from_utf8_lossy(&small_json.stderr).contains("system_page_allocs=0 "),
        "small JSON startup should stay inside BOOT_ARENA: {}",
        String::from_utf8_lossy(&small_json.stderr)
    );

    let spill = Command::new(env!("CARGO_BIN_EXE_qjs"))
        .args([
            "--raw",
            "-e",
            "let a = []; for (let i = 0; i < 4000; i++) a.push({x: i, y: i + 1}); a.length + a[3999].y;",
        ])
        .output()
        .expect("qjs spillover runs");
    assert!(spill.status.success(), "{spill:?}");
    assert_eq!(String::from_utf8_lossy(&spill.stdout).trim(), "8000");
    #[cfg(feature = "alloc-counters")]
    assert!(
        !String::from_utf8_lossy(&spill.stderr).contains("system_page_allocs=0 "),
        "large allocation must spill from BOOT_ARENA into 64 KiB slabs: {}",
        String::from_utf8_lossy(&spill.stderr)
    );

    // Exercise single-threaded hot_free churn + overflow + slab recycling +
    // guard drop flush across repeated object/array allocation waves.
    let churn = Command::new(env!("CARGO_BIN_EXE_qjs"))
        .args([
            "--raw",
            "-e",
            "let sum = 0; for (let r = 0; r < 10; r++) { let b = []; for (let i = 0; i < 1500; i++) b.push({a: i, b: i + r}); sum += b[1499].b; } sum;",
        ])
        .output()
        .expect("qjs churn runs");
    assert!(churn.status.success(), "{churn:?}");
    assert_eq!(String::from_utf8_lossy(&churn.stdout).trim(), "15035");
}
