use super::*;

fn rules(list: &[&str], persons: &[&str]) -> Rules {
    let persons = persons.iter().map(|s| s.to_string()).collect();
    Rules { hosts: List::parse(list).0, persons, asks: true }
}

fn hosts(r: Rules) -> Hosts {
    let state = Arc::new(State::default());
    let (stop, _) = tokio::sync::oneshot::channel();
    let h = Hosts { state, way: Way::Port(4567), _stop: stop };
    h.set(r);
    h
}

fn refused(host: &str) -> Refused {
    Refused { host: host.into(), why: Why::NotListed }
}

#[test]
fn while_the_persons_list_stays_a_changed_one_only_narrows_the_running_session() {
    let person: Vec<String> = vec!["*.example.com".into()];
    let h = hosts(rules(&["a.example.com"], &["*.example.com"]));
    let next = |r: Option<Rules>, persons: &[String]| {
        let (r, held) = h.next(r, persons);
        (r.map(|r| r.hosts.written()), held)
    };
    // The project's file, which the agent may write, takes its narrowing away, or widens it.
    assert_eq!(
        next(Some(rules(&["*.example.com"], &["*.example.com"])), &person),
        (Some(vec!["a.example.com".into()]), true)
    );
    assert_eq!(next(None, &person), (Some(vec!["a.example.com".into()]), true));
    // It narrows more: at once.
    assert_eq!(next(Some(rules(&["none"], &["*.example.com"])), &person), (Some(vec!["none".into()]), false));
    assert_eq!(
        next(Some(rules(&["a.example.com"], &["*.example.com"])), &person),
        (Some(vec!["a.example.com".into()]), false)
    );
    // The person changed their own list, or took it away: as they say.
    let theirs: Vec<String> = vec!["b.test".into()];
    assert_eq!(next(Some(rules(&["b.test"], &["b.test"])), &theirs), (Some(vec!["b.test".into()]), false));
    assert_eq!(next(None, &[]), (None, false));
}

#[test]
fn a_host_is_asked_about_once_and_a_private_address_never() {
    let h = hosts(rules(&["a.test"], &["a.test"]));
    let private = Refused { host: "a.test".into(), why: Why::Private("10.0.0.1, a private address".into()) };
    let all = [refused("b.test"), private.clone(), refused("c.test:8443")];
    assert_eq!(h.askable(&all, Some(1)), ["b.test", "c.test:8443"]);
    h.answer("b.test", true);
    h.answer("c.test:8443", false);
    assert!(h.askable(&all, Some(1)).is_empty());
    assert!(h.state.names("b.test", 443) && !h.state.names("c.test", 8443));
    // What the person let through is not said to be refused any more; the rest is.
    let note = h.note(&all).expect("a note");
    assert!(!note.contains("b.test") && note.contains("c.test:8443") && note.contains("10.0.0.1"), "{note}");
    assert_eq!(h.note(&[refused("b.test")]), None);
    // Nobody answered in a turn: no more in that one.
    h.nobody(Some(1));
    assert!(h.askable(&[refused("d.test")], Some(1)).is_empty());
    assert_eq!(h.askable(&[refused("d.test")], Some(2)), ["d.test"]);
    // An administrator's list: the person is not asked to go past it.
    h.set(Rules { asks: false, ..rules(&["a.test"], &[]) });
    assert!(h.askable(&[refused("d.test")], Some(2)).is_empty());
    assert!(h.note(&[refused("d.test")]).is_some_and(|n| n.contains("administrator")));
}

#[test]
fn a_yes_to_a_name_is_none_to_a_private_address() {
    let h = hosts(rules(&["a.test"], &[]));
    h.answer("10.0.0.1", true);
    let ip = |t: &str| t.parse().expect("an address");
    assert!(!h.state.has(ip("10.0.0.1"), 443) && !h.state.lets(ip("10.0.0.1"), 443));
    // A public one the person was asked about is let through, as they were told.
    assert_eq!(h.askable(&[refused("93.184.215.14")], None), ["93.184.215.14"]);
    h.answer("93.184.215.14", true);
    assert!(h.state.lets(ip("93.184.215.14"), 443) && !h.state.lets(ip("93.184.215.14"), 22));
    assert!(!h.state.lets(ip("93.184.215.15"), 443));
}

#[test]
fn refusals_are_kept_since_a_mark_each_host_once_and_not_without_end() {
    let h = hosts(rules(&["a.test"], &[]));
    h.state.refuse("before.test", 443, Why::NotListed);
    let mark = h.mark();
    for _ in 0..3 {
        h.state.refuse("b.test", 443, Why::NotListed);
        h.state.refuse("fd00::1", 22, Why::NotListed);
    }
    assert_eq!(h.since(mark), [refused("b.test"), refused("[fd00::1]:22")]);
    for i in 0..(KEPT * 2) {
        h.state.refuse(&format!("h{i}.test"), 443, Why::NotListed);
    }
    assert_eq!(h.since(0).len(), KEPT);
}

/// macOS's profile: nothing after the denials lets more than the proxy's port and the few services through.
#[test]
fn on_macos_only_the_proxys_port_is_left_of_the_network() {
    let h = Arc::new(hosts(rules(&["a.test"], &[])));
    let s = Sandbox {
        kind: Kind::SandboxExec,
        network: true,
        hosts: None,
        writable: vec![],
        read_only: vec![],
        hidden: vec![],
        engine: None,
    };
    let (_, a) = s.clone().reaching(h.clone()).wrap("bash", &["-c".into(), "x".into()], Path::new("/"));
    let profile = &a[1];
    let after = &profile[profile.find("(deny network*)").expect("denied")..];
    assert_eq!(after.matches("(allow network").count(), 1, "{after}");
    assert!(after.contains("(allow network-outbound (remote ip \"localhost:4567\"))"), "{after}");
    let lookups = after.find("(deny mach-lookup)").expect("denied");
    assert!(after[lookups..].find("(allow mach-lookup").is_some_and(|i| i > 0));
    assert!(!after.contains("trustd") && !after.contains("dnssd") && !after.contains("launchservices"), "{after}");
    assert!(a.contains(&"HTTPS_PROXY=http://127.0.0.1:4567".to_string()));
    assert_eq!(a[a.len() - 3..], ["bash", "-c", "x"]);
    // With the network shut the list opens nothing.
    let shut = Sandbox { network: false, ..s.reaching(h) };
    let (_, a) = shut.wrap("bash", &[], Path::new("/"));
    assert!(!a[1].contains("4567") && !a.iter().any(|x| x.contains("PROXY")), "{a:?}");
}

/// Run by root, a command would else have root's capabilities in it, and take the covers away.
#[cfg(target_os = "linux")]
#[test]
fn a_command_held_to_a_list_has_no_capabilities_even_when_root_starts_it() {
    let s = Sandbox {
        kind: Kind::Bubblewrap("/usr/bin/bwrap".into()),
        network: true,
        hosts: None,
        writable: vec![],
        read_only: vec![],
        hidden: vec![],
        engine: None,
    };
    let h = Arc::new(hosts(rules(&["a.test"], &[])));
    let (_, a) = s.reaching(h).wrap("true", &[], Path::new("/"));
    let end = a.iter().position(|x| x == "--").expect("its end");
    assert!(a[..end].windows(2).any(|w| w == ["--cap-drop", "ALL"]), "{a:?}");
}

#[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")))]
#[test]
fn the_filter_leaves_the_sockets_a_namespace_holds_and_no_others() {
    let bytes = filter::sockets().expect("written for this processor");
    let program: Vec<(u16, usize, usize, u32)> = bytes
        .chunks(8)
        .map(|c| {
            let k = u32::from_ne_bytes([c[4], c[5], c[6], c[7]]);
            (u16::from_ne_bytes([c[0], c[1]]), usize::from(c[2]), usize::from(c[3]), k)
        })
        .collect();
    // The program run as the kernel would, on a call's number, its ABI and its first argument.
    let run = |nr: u32, arch: u32, first: u32| {
        let (mut i, mut a) = (0, 0u32);
        loop {
            let (code, yes, no, k) = program[i];
            i += 1;
            match code {
                0x20 => {
                    a = match k {
                        0 => nr,
                        4 => arch,
                        16 => first,
                        _ => panic!("loads {k}"),
                    }
                }
                0x15 => i += if a == k { yes } else { no },
                0x35 => i += if a >= k { yes } else { no },
                0x06 => return k,
                _ => panic!("{code}"),
            }
        }
    };
    use nix::libc::{SYS_io_uring_setup, SYS_keyctl, SYS_read, SYS_socket};
    const ALLOW: u32 = 0x7fff_0000;
    let (native, small, call) =
        if cfg!(target_arch = "x86_64") { (0xC000_003E, 0x4000_0003, 359) } else { (0xC000_00B7, 0x4000_0028, 281) };
    for kind in [1, 2, 10, 16] {
        assert_eq!(run(SYS_socket as u32, native, kind), ALLOW, "{kind}");
    }
    // A packet socket, Bluetooth, the kernel's ciphers, a virtual machine's socket, XDP.
    for kind in [0, 17, 31, 38, 40, 44, u32::MAX] {
        assert_eq!(run(SYS_socket as u32, native, kind) >> 16, 5, "{kind}");
    }
    assert_eq!(run(SYS_read as u32, native, 40), ALLOW);
    for n in [SYS_io_uring_setup, SYS_keyctl] {
        assert_eq!(run(n as u32, native, 0) >> 16, 5);
    }
    assert_eq!(run(SYS_socket as u32 | 0x4000_0000, native, 1) >> 16, 5, "x32");
    assert_eq!(run(call, small, 1) >> 16, 5, "a 32-bit program has no sockets");
    assert_eq!(run(3, small, 0), ALLOW, "and runs");
    assert_eq!(run(3, 0xdead_beef, 0), 0x8000_0000, "another ABI ends the program");
}

/// The filter is read where a command's start is told to, and nobody changes it there.
#[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")))]
#[test]
fn the_filter_lies_where_no_command_can_change_it() {
    use std::io::Write;
    let place = filter::place().expect("written for this processor");
    assert_eq!(Some(std::fs::read(&place).expect("read")), filter::sockets());
    assert_eq!(filter::place(), Some(place.clone()), "one for all");
    let wrote = std::fs::OpenOptions::new().write(true).open(&place).and_then(|mut f| f.write_all(b"x"));
    assert!(wrote.is_err(), "sealed");
    assert!(std::fs::OpenOptions::new().write(true).truncate(true).open(&place).is_err(), "sealed");
}

#[test]
fn a_command_that_found_no_network_is_known_by_its_words() {
    for said in [
        "curl: (6) Could not resolve host: example.com",
        "warning: spurious network error: [6] Couldn't resolve host name (Could not resolve hostname)",
        "npm error code EAI_AGAIN\nnpm error request to https://registry.npmjs.org/x failed",
        "npm error code ENOTFOUND",
        "Temporary failure in name resolution",
        "connect ENETUNREACH 192.0.2.1:443",
        "go: dial tcp: lookup proxy.golang.org on [::1]:53: read udp: connection refused",
        "dial tcp: lookup proxy.golang.org: no such host",
    ] {
        assert!(found_no_network(said), "{said}");
    }
    for said in ["", "test result: FAILED. 1 failed", "error: connection refused by the mock", "no such file"] {
        assert!(!found_no_network(said), "{said}");
    }
}

/// A shut network is said where a command's own words show that it looked for one, and only there.
#[test]
fn a_failed_command_is_told_that_there_is_no_network() {
    let d = tempfile::tempdir().expect("temp");
    let ws = ca_workspace::Workspace::open(d.path(), &[]).expect("ws");
    let mut ctx = crate::Context::new(std::sync::Arc::new(ws), None, std::time::Duration::from_secs(5));
    let failed = || crate::Output::error("curl: (6) Could not resolve host: example.com");
    let said = |ctx: &crate::Context, o| Watch::of(ctx).said(o).text;
    assert!(!said(&ctx, failed()).contains("sandboxNetwork"), "no sandbox");
    for (network, told) in [(true, false), (false, true)] {
        let s = crate::sandbox::Sandbox::new(
            crate::sandbox::Kind::SandboxExec,
            network,
            &[d.path().to_path_buf()],
            &[],
            None,
            &[],
            None,
        );
        assert_eq!(s.told().is_some(), told);
        ctx.sandbox = Some(std::sync::Arc::new(s));
        assert_eq!(said(&ctx, failed()).contains("tools.sandboxNetwork"), told, "network: {network}");
        assert!(!said(&ctx, crate::Output::error("1 test failed")).contains("sandboxNetwork"));
        ctx.as_root = true;
        assert!(!said(&ctx, failed()).contains("sandboxNetwork"), "as root there is no sandbox");
        ctx.as_root = false;
    }
}

/// A session is not refused its list for a socket that went while its sandbox was tried.
#[cfg(target_os = "linux")]
#[test]
fn a_sandbox_tried_out_as_a_socket_went_is_tried_once_more() {
    use crate::sandbox::fake::{sandbox_that_fails_once, starts};
    let d = tempfile::tempdir().expect("temp");
    let s = sandbox_that_fails_once(d.path());
    assert_eq!((Hosts::try_out(&s), starts(d.path())), (Ok(()), 2));
}

/// The folder of a program that was killed is taken away by the next, one in use is not.
#[cfg(target_os = "linux")]
#[test]
fn a_dead_programs_folder_goes_and_a_living_ones_stays() {
    let (dead, alive) = (folder().expect("made"), folder().expect("made"));
    drop(std::os::unix::net::UnixListener::bind(dead.join(SOCKET)).expect("bound"));
    let _listens = std::os::unix::net::UnixListener::bind(alive.join(SOCKET)).expect("bound");
    // A program another test starts just then holds the closed socket too, until it is itself: looked at again.
    let mut made = vec![folder().expect("made")];
    for _ in 0..200 {
        if !dead.exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
        made.push(folder().expect("made"));
    }
    assert!(!dead.exists() && alive.exists() && made.iter().all(|m| m.exists()));
    for d in made.into_iter().chain([alive]) {
        std::fs::remove_dir_all(d).expect("removed");
    }
}

#[test]
fn a_failed_command_that_looked_for_another_way_is_told_there_is_none() {
    let (_d, mut ctx) = crate::testing::context();
    let failed =
        || crate::Output::error("Exit code 128\nssh: Could not resolve hostname github.com: Name or service not known");
    assert_eq!(Watch::of(&ctx).said(failed()), failed(), "no list, no word");
    let h = Arc::new(hosts(rules(&["a.test"], &[])));
    let s = Sandbox {
        kind: Kind::SandboxExec,
        network: true,
        hosts: None,
        writable: vec![],
        read_only: vec![],
        hidden: vec![],
        engine: None,
    };
    ctx.sandbox = Some(Arc::new(s.reaching(h.clone())));
    let watch = Watch::of(&ctx);
    assert!(watch.said(failed()).text.contains("only through a proxy"));
    h.state.refuse("b.test", 443, Why::NotListed);
    let said = watch.said(crate::Output { whole: Some("all".into()), ..crate::Output::error("Exit code 56") });
    assert!(said.text.ends_with("Do not look for a way round.)") && said.text.contains("b.test"), "{}", said.text);
    assert!(said.whole.is_some_and(|w| w.contains("b.test")));
}
