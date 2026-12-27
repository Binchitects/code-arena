//! A virtual machine's screen is given to be shown: `virsh` stands in for the hypervisor, in a process of its own whose
//! PATH holds it.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

const INSIDE: &str = "CA_TEST_VM_SCREEN";

#[test]
fn a_virtual_machines_screen_is_given_to_be_shown() {
    let d = tempfile::tempdir().expect("temp");
    let virsh = d.path().join("virsh");
    std::fs::write(&virsh, "#!/bin/sh\nprintf 'P6\\n1 1\\n255\\nabc' > \"$3\"\n").expect("write");
    std::fs::set_permissions(&virsh, std::fs::Permissions::from_mode(0o755)).expect("mode");
    let out = std::process::Command::new(std::env::current_exe().expect("this test"))
        .args(["--exact", "inside", "--ignored", "--nocapture"])
        .env("PATH", format!("{}:/usr/bin:/bin", d.path().display()))
        .env(INSIDE, d.path())
        .output()
        .expect("run");
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success() && said.contains("1 passed"), "{said}{}", String::from_utf8_lossy(&out.stderr));
}

/// Run by the test above, where the stand-in is the hypervisor.
#[test]
#[ignore = "run by the test above"]
fn inside() {
    let Some(dir) = std::env::var_os(INSIDE).map(PathBuf::from) else { return };
    let ws = ca_workspace::Workspace::open(&dir, &[]).expect("workspace");
    let ctx = ca_tools::Context::new(Arc::new(ws), None, Duration::from_secs(30));
    let tool = ca_tools::builtin().into_iter().find(|t| t.def().name == "vm_screenshot").expect("the tool");
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime");
    let o = rt.block_on(tool.run(serde_json::json!({"vm": "box", "hypervisor": "libvirt"}), &ctx));
    assert!(!o.is_error, "{}", o.text);
    let [picture] = &o.pictures[..] else { panic!("{:?}", o.pictures) };
    assert_eq!(std::fs::read(picture).expect("the file"), b"P6\n1 1\n255\nabc");
    assert!(o.text.contains(&picture.file_name().expect("a name").to_string_lossy().into_owned()), "{}", o.text);
}
