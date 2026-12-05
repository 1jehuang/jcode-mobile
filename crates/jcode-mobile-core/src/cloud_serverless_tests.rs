//! Exercise the production SSH command through a real shell, without a cloud
//! account, network, or real jcode process.
use super::REMOTE_COMMAND;
use std::os::unix::fs::PermissionsExt;

struct Fixture(std::path::PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn launch(exit: i32) -> std::process::Output {
    let root = Fixture(std::env::temp_dir().join(format!(
        "jcode-mobile-serverless-launch-{}",
        uuid::Uuid::new_v4()
    )));
    let bin = root.0.join(".local/bin");
    std::fs::create_dir_all(&bin).unwrap();
    let script = bin.join("jcode");
    std::fs::write(
        &script,
        format!("#!/bin/sh\nprintf '%s\\n' \"$@\"\nexit {exit}\n"),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::process::Command::new("/bin/sh")
        .arg("-c")
        .arg(REMOTE_COMMAND)
        .env_clear()
        .env("HOME", &root.0)
        .env("PATH", "/usr/bin:/bin")
        // A VM may still default to local. The explicit flag must override it.
        .env("JCODE_SERVERLESS", "0")
        .output()
        .unwrap()
}

#[test]
fn cloud_bridge_explicitly_selects_serverless_even_on_local_default_vm() {
    let result = launch(0);
    assert!(result.status.success());
    assert_eq!(
        String::from_utf8(result.stdout).unwrap(),
        "--no-update\n--serverless\napi\n--stdio\n--require-serverless-context\n"
    );
    assert!(result.stderr.is_empty());
}

#[test]
fn serverless_launch_failure_never_retries_with_local_inference() {
    let result = launch(73);
    assert_eq!(result.status.code(), Some(73));
    assert_eq!(
        String::from_utf8(result.stdout).unwrap(),
        "--no-update\n--serverless\napi\n--stdio\n--require-serverless-context\n",
        "gateway failure must not execute another local jcode command"
    );
}
