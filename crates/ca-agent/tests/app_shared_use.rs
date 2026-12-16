//! A process that serves a session someone else may drive runs no provider app (a test binary of its own: the mark
//! is the whole process's).

use ca_agent::apps::{AppKind, Apps};

#[test]
fn no_app_runs_in_a_process_marked_shared() {
    assert_eq!(ca_agent::apps::shared_use(), None);
    let mut apps = Apps::from_names(&["copilot".into()]);
    apps.path = Some(std::ffi::OsString::new());
    assert!(apps.launch(AppKind::Copilot).expect_err("not on PATH").contains("not installed"));
    ca_agent::apps::set_shared_use("this session is shared with Arena's Code Studio");
    let e = apps.launch(AppKind::Copilot).expect_err("shared");
    assert_eq!(
        e,
        "GitHub Copilot CLI is not used here: this session is shared with Arena's Code Studio, and an app's sign-in is for its own person on their own machine"
    );
}
