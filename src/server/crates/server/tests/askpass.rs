//! The binary doubles as the SSH_ASKPASS helper of the SSH tunnels.

#[test]
fn askpass_mode_prints_the_secret_and_exits() {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_dblumi-server"))
        .arg("Password for deploy@bastion:")
        .env("DBLUMI_ASKPASS_SECRET", "s3cr3t with spaces")
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim_end(), "s3cr3t with spaces");
}
