//! The seccomp filter of commands held to a list of hosts. A network namespace keeps a program from the machine's
//! network, but not from every socket there is: a virtual machine's socket to its host (`AF_VSOCK`) belongs to no
//! namespace. So only the kinds a command needs are left (Unix, IPv4, IPv6 and netlink, all bound to the namespace), and
//! two other ways to have one made are taken away: io_uring, which makes sockets by itself, and the kernel's keys, whose
//! `dns_resolver` has a program of the host's look a name up.

/// The filter, as bubblewrap's `--seccomp` reads it; `None` on a processor it is not written for.
#[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")))]
pub(super) fn sockets() -> Option<Vec<u8>> {
    use nix::libc::{AF_INET, AF_INET6, AF_NETLINK, AF_UNIX, EAFNOSUPPORT, ENOSYS};
    use nix::libc::{SYS_add_key, SYS_io_uring_setup, SYS_keyctl, SYS_request_key, SYS_socket};
    // BPF_LD | BPF_W | BPF_ABS, BPF_JMP | BPF_JEQ | BPF_K, BPF_JMP | BPF_JGE | BPF_K, BPF_RET | BPF_K.
    const LOAD: u16 = 0x20;
    const IS: u16 = 0x15;
    const AT_LEAST: u16 = 0x35;
    const RETURN: u16 = 0x06;
    // SECCOMP_RET_ALLOW, SECCOMP_RET_KILL_PROCESS, and SECCOMP_RET_ERRNO, to which the error is added.
    const ALLOW: u32 = 0x7fff_0000;
    const END: u32 = 0x8000_0000;
    const ERROR: u32 = 0x0005_0000;
    // Where seccomp_data has the call's number, its ABI and its first argument's lower half (little-endian).
    const NR: u32 = 0;
    const ARCH: u32 = 4;
    const FIRST: u32 = 16;
    // The machine's own ABI, then the 32-bit one it also runs (i386, ARM), with that one's calls that make a socket or
    // reach a key (i386's socketcall, whose kind of socket no filter can read, with them): a 32-bit program has no
    // sockets at all.
    #[cfg(target_arch = "x86_64")]
    const ABI: (u32, u32, &[u32]) = (0xC000_003E, 0x4000_0003, &[102, 359, 425, 286, 287, 288]);
    #[cfg(target_arch = "aarch64")]
    const ABI: (u32, u32, &[u32]) = (0xC000_00B7, 0x4000_0028, &[281, 425, 309, 310, 311]);
    let (native, small, theirs) = ABI;
    let no_call = ERROR | ENOSYS as u32;
    let mut p: Vec<(u16, u8, u8, u32)> = Vec::new();
    // "If it is N, that is the answer": a check and its return, passed over otherwise.
    let given = |p: &mut Vec<(u16, u8, u8, u32)>, n: u32, answer: u32| {
        p.push((IS, 0, 1, n));
        p.push((RETURN, 0, 0, answer));
    };
    p.push((LOAD, 0, 0, ARCH));
    // The 32-bit ABI's part: its own check, a load, its calls and the end, passed over by a call of the machine's own.
    p.push((IS, (4 + 2 * theirs.len()) as u8, 0, native));
    p.push((IS, 1, 0, small));
    p.push((RETURN, 0, 0, END));
    p.push((LOAD, 0, 0, NR));
    for n in theirs {
        given(&mut p, *n, no_call);
    }
    p.push((RETURN, 0, 0, ALLOW));
    p.push((LOAD, 0, 0, NR));
    // x86-64's x32 calls are its own numbers with this bit set.
    p.push((AT_LEAST, 0, 1, 0x4000_0000));
    p.push((RETURN, 0, 0, no_call));
    for n in [SYS_io_uring_setup, SYS_add_key, SYS_request_key, SYS_keyctl] {
        given(&mut p, n as u32, no_call);
    }
    p.push((IS, 1, 0, SYS_socket as u32));
    p.push((RETURN, 0, 0, ALLOW));
    p.push((LOAD, 0, 0, FIRST));
    for kind in [AF_UNIX, AF_INET, AF_INET6, AF_NETLINK] {
        given(&mut p, kind as u32, ALLOW);
    }
    p.push((RETURN, 0, 0, ERROR | EAFNOSUPPORT as u32));
    let mut bytes = Vec::with_capacity(p.len() * 8);
    for (code, yes, no, value) in p {
        bytes.extend(code.to_ne_bytes());
        bytes.extend([yes, no]);
        bytes.extend(value.to_ne_bytes());
    }
    Some(bytes)
}

#[cfg(all(target_os = "linux", not(any(target_arch = "x86_64", target_arch = "aarch64"))))]
pub(super) fn sockets() -> Option<Vec<u8>> {
    None
}
