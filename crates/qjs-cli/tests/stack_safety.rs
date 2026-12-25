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
