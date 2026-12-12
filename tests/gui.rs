#![cfg(windows)]

use std::process::Command;

#[test]
fn invalid_launch_arguments_exit_silently_without_starting_a_session() {
    for args in [
        &["--tray", "extra"][..],
        &["--enable"],
        &["--help"],
        &["observe"],
        &["cosmetic"],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_kakaotalk-adblock"))
            .args(args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty() && output.stderr.is_empty());
    }
}
