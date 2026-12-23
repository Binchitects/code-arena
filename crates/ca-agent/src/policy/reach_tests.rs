//! The tricks a deny rule has to see through, the harmless text it has to leave alone, and what "always" covers.

use super::super::*;
use serde_json::json;

fn denying(rule: &str) -> Policy {
    Policy::new(Mode::Yolo, Rules::from_setting(&json!({ "deny": [rule] })))
}

fn refused(p: &Policy, command: &str) -> bool {
    matches!(p.decide("run_shell", Kind::Shell, command), Decision::Refuse(_))
}

/// Every command of `list` that is not (or is, for `want` false) refused, together, so that one run shows them all.
fn check(rule: &str, list: &[&str], want: bool) {
    let p = denying(rule);
    let wrong: Vec<&&str> = list.iter().filter(|c| refused(&p, c) != want).collect();
    assert!(wrong.is_empty(), "{rule}: {} be refused:\n{wrong:#?}", if want { "must" } else { "must not" });
}

#[test]
fn a_deny_rule_sees_the_program_past_what_starts_it() {
    check(
        "run_shell(rm *)",
        &[
            "env rm -rf x",
            "env -i A=1 rm x",
            "env -u HOME rm x",
            "env -uHOME rm x",
            "env -S 'rm -rf x'",
            "env -S'rm -rf x'",
            "env --split-string='rm -rf x'",
            "env -iS 'rm -rf x'",
            "/usr/bin/env rm x",
            "timeout 5 rm x",
            "timeout -k 1 5 rm x",
            "timeout -s KILL 5 rm x",
            "timeout --signal=KILL 5 rm x",
            "nohup rm x",
            "nohup rm x &",
            "nice rm x",
            "nice -n 5 rm x",
            "nice -n5 rm x",
            "nice -5 rm x",
            "ionice -c2 -n 7 rm x",
            "stdbuf -oL rm x",
            "stdbuf --output L rm x",
            "setsid -f rm x",
            "time rm x",
            "time -p rm x",
            "/usr/bin/time -o log rm x",
            "flock /tmp/lock rm x",
            "flock -w 5 /tmp/lock rm x",
            "flock /tmp/lock -c 'rm x'",
            "taskset 1 rm x",
            "taskset -c 0 rm x",
            "chrt -f 10 rm x",
            "watch -n 1 rm x",
            "watch -d rm x",
            "watch 'ls; rm x'",
            "command rm x",
            "command -p rm x",
            "builtin command rm x",
            "exec rm x",
            "exec -a ls rm x",
            "busybox rm x",
            "chroot /mnt rm x",
            "caffeinate -t 5 rm x",
            "strace -f -o log rm x",
            "sudo rm -rf x",
            "sudo -u root -n rm x",
            "sudo -nu root rm x",
            "doas -u root rm x",
            "su -c 'rm x' root",
            "xargs rm",
            "ls | xargs rm",
            "ls | xargs -n 1 rm -f",
            "ls | xargs -0rn1 rm",
            "ls | xargs -0n 1 rm",
            "ls | xargs -I {} rm {}",
            "ls | xargs -i rm {}",
            "ls | xargs --max-args 1 rm",
            "env nice -n 5 timeout 3 nohup rm x",
            "ls | xargs env timeout 5 rm",
            "ls | xargs sh -c 'rm \"$@\"' _",
            "nohup sh -c 'env rm x'",
            "find . -exec rm {} +",
            "find . -name a -exec rm {} \\;",
            "find . -execdir rm -f {} ';'",
            "find . -ok rm {} \\;",
            "find . -exec true {} \\; -exec env rm {} +",
            "find . -exec sh -c 'rm \"$1\"' _ {} \\;",
            "fd -e log -x rm",
            "eval rm x",
            "eval 'env rm x'",
            "trap 'rm x' EXIT",
            "echo 'rm -rf x' | sh",
            "printf 'ls\\nrm x\\n' | bash -s",
            "bash <<< 'rm x'",
            "bash -c -e 'rm x'",
            "bash -o pipefail -c 'rm x'",
            "bash -c -o pipefail 'rm x'",
            "fish --command='rm x'",
            "sudo A=1 -- sh -c 'rm x'",
            "env - rm x",
            "e\\nv rm x",
            "find . -type f -print0 | xargs -0 rm --",
            "find . -exec bash -c 'for f; do rm \"$f\"; done' _ {} +",
            "bash -c \"bash -c \\\"rm x\\\"\"",
            "sh -c rm\\ x",
            "sh -ec -- 'rm x'",
            "parallel rm ::: a b",
            "echo rm x | sudo sh",
        ],
        true,
    );
}

#[test]
fn a_deny_rule_sees_the_program_past_assignments_redirects_and_the_shells_own_words() {
    check(
        "run_shell(rm *)",
        &[
            "FOO=1 rm x",
            "FOO=1 BAR='a b' rm x",
            "FOO=$(date +%s) rm x",
            "FOO=\"$(date +%s)\" env rm x",
            "FOO=`date +%s` rm x",
            "FOO+=1 rm x",
            "a[0]=1 rm x",
            "if true; then rm x; fi",
            "if rm x; then ls; fi",
            "if false; then ls; elif rm x; then ls; else rm y; fi",
            "if false; then ls; else env rm y; fi",
            "for f in a b; do rm $f; done",
            "for f in a b\ndo\n  rm $f\ndone",
            "while true; do rm x; done",
            "until rm x; do sleep 1; done",
            "while read f; do nice rm \"$f\"; done",
            "! rm x",
            "{ rm x; }",
            "(rm x)",
            "( rm x )",
            "((true)); (cd y && (rm x))",
            "f() { rm x; }; f",
            "f () { rm x; }; f",
            "function f { rm x; }; f",
            "case x in x) rm x;; esac",
            "case x in (x) rm x;; esac",
            "coproc rm x",
            ">out rm x",
            "2>/dev/null rm x",
            "2> /dev/null rm x",
            "<in env >out rm x",
            "rm>/dev/null x",
            "&>log rm x",
            "env \\\n  rm x",
            "r\\\nm x",
            "ls # it's here\nrm x",
            "cat > a <<EOF\nit's\nEOF\nrm x",
            "cat > a <<'EOF'\nit's\nEOF\nenv rm x",
            "git commit -m \"$(cat <<'EOF'\nit's done\nEOF\n)\" && rm x",
            "bash <<EOF\nenv rm x\nEOF",
            "{rm,-rf,x}",
            "echo a \\\n# it's\nenv rm x",
            "echo \\ # ; env rm x",
            "echo a#it ; env rm x",
            "x=$((1<<2))\nenv rm x",
            "((x=1<<2))\nenv rm x",
            "cat <<EOF | sh\nenv rm x\nEOF",
            "cat <<EOF\nit's $(env rm x)\nEOF",
            "cat <<-'EOF'\n\tit's\n\tEOF\nenv rm x",
            "npm test\r\nenv rm x",
            "if [ 1 ]; then\r\n\trm x\r\nfi\r\n",
            "time { rm x; }",
            "[ -f x ] && { rm x; } > log",
            "a=(1 2) rm x",
        ],
        true,
    );
}

#[test]
fn a_deny_rule_sees_the_program_however_its_name_is_written() {
    check(
        "run_shell(rm *)",
        &[
            "r\\m x",
            "\\rm x",
            "\"rm\" x",
            "'rm' x",
            "r\"\"m x",
            "r''m x",
            "'r'm x",
            "/bin/r\\m x",
            "\"/bin/rm\" x",
            "env \"rm\" x",
            "$'rm' x",
            "$'\\x72m' x",
            "$'\\162m' x",
            "$\"rm\" x",
            "echo $'a\\'' ; env rm x ; echo $'\\''",
            "rm\tx",
            "RM x",
            "echo `echo \\`rm x\\``",
        ],
        true,
    );
    // Options of git before its subcommand, blanks and quotes between the words of a rule.
    check(
        "run_shell(git push *)",
        &[
            "git -C sub push --force",
            "git -c a=b push x",
            "git --git-dir=.git --no-pager push x",
            "env git  push   x",
            "git \"push\" x",
            "if true; then git push x; fi",
        ],
        true,
    );
}

#[test]
fn a_deny_rule_sees_what_the_shells_of_windows_are_given() {
    check(
        "run_shell(rm *)",
        &[
            "cmd /c rm x",
            "cmd.exe /d /s /c \"rm x\"",
            "cmd /c \"r^m x\"",
            "cmd /c @rm x",
            "cmd /c env rm x",
            "cmd /c (rm x)",
            "cmd /c C:\\bin\\rm.exe x",
            "cmd /c \"C:\\bin\\rm x\"",
            "C:\\bin\\rm.exe x",
            ".\\rm.exe x",
            "\"C:\\Program Files\\bin\\rm.exe\" x",
            "RM.EXE x",
            "pwsh -c \"env rm x\"",
            "pwsh -Command \"& 'rm' x\"",
            "pwsh -Command \"if (1) { rm x }\"",
            "powershell \"ls | % { rm $_ }\"",
            "powershell \"ls | % {rm $_}\"",
            "powershell iex 'rm x'",
            "r`m x",
        ],
        true,
    );
    check("run_shell(Remove-Item *)", &["remove-item x", "pwsh -c 'if (1) { REMOVE-ITEM x }'"], true);
}

#[test]
fn a_deny_rule_leaves_harmless_text_alone() {
    check(
        "run_shell(rm *)",
        &[
            "echo \"rm x\"",
            "echo 'rm x'",
            "echo rm x",
            "echo then rm x",
            "echo \"(rm x)\"",
            "echo '{ rm x; }'",
            "printf '%s' 'rm x' | cat",
            "cat rm.txt",
            "./rm.txt x",
            "git rm x",
            "git commit -m 'rm x'",
            "git commit -m \"env rm x (rm y)\"",
            "grep -rn 'env rm x' .",
            "env grep rm x",
            "timeout 5 grep rm x",
            "xargs grep rm x",
            "nice echo rm x",
            "command -v rm x",
            "command -pv rm x",
            "for rm in a b; do echo $rm; done",
            "case rm in a) ls;; esac",
            "files=(rm x)",
            "FOO=rm ls x",
            "FOO='rm x' ls",
            "FOO=/bin/rm ls x",
            "find . -name rm -o -name x",
            "find . \\( -name x -o -name rm \\) -print",
            "find . -exec grep rm {} +",
            "find . -exec grep -l x {} + -name rm",
            "ls > rm x",
            "ls 2> rm x",
            "rmdir x",
            "docker run --rm x",
            "npm run rm x",
            "bash rm.sh x",
            "git log --format='%h (rm x)'",
            "awk '{ rm x }' f",
            "[ rm = x ]",
            "echo {rm,x}",
            "echo $((1+2)) rm x",
            "git log --grep 'rm x'",
            "python3 - <<'EOF'\n# (rm x)\nprint('rm x')\nEOF",
            "cat > notes.md <<'EOF'\nOld files go (rm -rf build), then\nenv rm x is run.\nEOF",
            "git commit -m \"$(cat <<'EOF'\nfix: it's gone (rm -rf build)\nEOF\n)\"",
        ],
        false,
    );
    check("run_shell(git push *)", &["git -C push status", "git commit -m 'git push x'", "git stash push x"], false);
}

#[test]
fn an_allow_rule_passes_none_of_these_readings() {
    let p = Policy::new(
        Mode::Ask,
        Rules::from_setting(&json!({"allow": ["run_shell(npm test*)", "run_shell(git status*)"]})),
    );
    for c in [
        "env npm test",
        "timeout 5 npm test",
        "FOO=1 npm test",
        "if true; then npm test; fi",
        "(npm test)",
        "{ npm test; }",
        "find . -exec npm test {} +",
        "\"npm\" test",
        "n\\pm test",
        "/tmp/npm test",
        "NPM test",
        "npm  test",
        "git -c core.fsmonitor=evil status",
        "xargs npm test",
        "npm test # it's",
        "npm test <<EOF\nEOF",
        "echo 'npm test' | sh",
    ] {
        assert_eq!(p.decide("run_shell", Kind::Shell, c), Decision::Ask, "{c}");
    }
}

#[test]
fn always_covers_only_the_very_command_where_later_words_decide_what_runs() {
    for (said, other) in [
        ("find . -name x", "find . -delete"),
        ("fd x", "fd x -x rm"),
        ("git -c a=b status", "git -c core.pager=evil log"),
        ("git -C sub status", "git -C sub push"),
        ("git --no-pager log", "git --no-pager push"),
        ("git submodule status", "git submodule foreach evil"),
        ("git config user.name", "git config alias.x !evil"),
        ("xargs ls", "xargs ls -la"),
        ("env ls", "env ls -la"),
        ("env A=1 ls", "env A=1 rm x"),
        ("timeout 5 npm test", "timeout 5 rm x"),
        ("nice npm test", "nice npm publish"),
        ("nohup npm test", "nohup npm publish"),
        ("command npm test", "command npm publish"),
        ("A=1 B=2 ls", "A=1 B=2 rm x"),
        ("A=1 npm test", "A=1 npm publish"),
        ("! npm test", "! npm publish"),
        ("python3 -c pass", "python3 -c 'import evil'"),
        ("python3.12 -m pytest", "python3.12 -m evil"),
        ("node -e 1", "node -e 2"),
        ("node --test a.js", "node --test evil.js"),
        ("perl -e 1", "perl -e 2"),
        ("ruby -e 1", "ruby -e 2"),
        ("deno eval 1", "deno eval 2"),
        ("awk 1 f", "awk 1 g"),
        ("sed s/a/b/ f", "sed s/a/b/ -i g"),
        ("rm a", "rm a b"),
        ("/bin/rm a", "/bin/rm a b"),
        ("\"rm\" a", "\"rm\" a b"),
        ("mv a b", "mv a c"),
        ("tee a", "tee a b"),
        ("dd if=a", "dd if=a of=b"),
        ("curl http://a", "curl http://a -o b"),
        ("sort a", "sort a -o b"),
        ("ssh host ls", "ssh host rm x"),
        ("docker run a", "docker run a rm x"),
        ("npm --prefix a test", "npm --prefix a publish"),
        ("npm \"run a\" b", "npm \"run c\" b"),
        ("npm exec a", "npm exec b"),
        ("make -C a", "make -C a install"),
        ("rg foo", "rg foo --pre evil"),
        ("eval ls", "eval ls x"),
        ("source a", "source a b"),
        ("RM.EXE a", "RM.EXE a b"),
        ("Remove-Item a", "Remove-Item a b"),
        ("del a", "del a b"),
    ] {
        let p = Policy::new(Mode::Ask, Rules::default());
        p.remember("run_shell", Kind::Shell, said);
        assert_eq!(p.decide("run_shell", Kind::Shell, other), Decision::Ask, "always for {said:?} covers {other:?}");
        // Narrower and not taken away: the same command again is not asked about, and the question says so.
        assert_eq!(p.decide("run_shell", Kind::Shell, said), Decision::Run, "{said}");
        assert_eq!(
            p.always_text("run_shell", Kind::Shell, said),
            Some(format!("Always for this session: no more questions for exactly this command: \"{said}\".")),
        );
        let background = format!("[in the background] {said}");
        assert_eq!(p.decide("run_shell", Kind::Shell, &background), Decision::Ask, "another way of waiting");
    }
    // An "always" for a command's first words never covers the narrower kind, nor the other way round.
    let p = Policy::new(Mode::Ask, Rules::default());
    p.remember("run_shell", Kind::Shell, "find .");
    assert_eq!(p.decide("run_shell", Kind::Shell, "find . -delete"), Decision::Ask);
}

#[test]
fn always_keeps_an_ordinary_commands_first_two_words() {
    for (said, other) in [
        ("npm test", "npm test -- a"),
        ("npm run dev", "npm run build"),
        ("cargo build", "cargo build --release"),
        ("cargo test -p a", "cargo test -p b"),
        ("git status", "git status --short"),
        ("git diff a", "git diff b"),
        ("make test", "make test V=1"),
        ("go test ./...", "go test ./a"),
        ("python3 manage.py test", "python3 manage.py test a"),
        ("./gradlew build", "./gradlew build --info"),
        ("ls -la", "ls -la src"),
        ("cat a", "cat a b"),
        ("cd foo", "cd foo"),
        ("npm test", "npm test"),
    ] {
        let p = Policy::new(Mode::Ask, Rules::default());
        p.remember("run_shell", Kind::Shell, said);
        assert_eq!(p.decide("run_shell", Kind::Shell, other), Decision::Run, "always for {said:?}, then {other:?}");
    }
}

#[test]
fn past_the_bound_a_deny_rule_refuses_and_always_is_not_offered() {
    let p = denying("run_shell(rm *)");
    let nested = |n: usize, inner: &str| format!("{}{inner}{}", "echo $(".repeat(n), ")".repeat(n));
    assert!(!refused(&p, &nested(5, "ls")), "a few levels are read");
    assert!(refused(&p, &nested(5, "env rm x")));
    assert!(refused(&p, &nested(200, "ls")), "past the bound it is not known what runs");
    let wrappers = format!("{}ls", "env ".repeat(500));
    assert!(refused(&p, &wrappers));
    // With no deny rule on commands it is not refused, and with one the reason says which it was
    // (the check for root asks about it).
    assert_eq!(denying("read_file(x)").decide("run_shell", Kind::Shell, &wrappers), Decision::Ask);
    let Decision::Refuse(why) = p.decide("run_shell", Kind::Shell, &wrappers) else { panic!("refused") };
    assert!(why.contains("run_shell(rm *)") && why.contains("too deep"), "{why}");
    let p = Policy::new(Mode::Ask, Rules::default());
    assert_eq!(p.always_text("run_shell", Kind::Shell, &wrappers), None);
    p.remember("run_shell", Kind::Shell, &wrappers);
    assert_eq!(p.decide("run_shell", Kind::Shell, &wrappers), Decision::Ask);
    // Too long to be shown whole in the question, so it could not be said what "always" covers.
    assert_eq!(p.always_text("run_shell", Kind::Shell, &format!("find . -name {}", "x".repeat(400))), None);
}

/// The work is counted, not timed: a walk that doubled at each level would not end at all, and one that called itself
/// at each would run out of stack.
#[test]
fn hostile_and_long_input_is_read_in_bounded_work() {
    let p = denying("run_shell(rm *)");
    let mut doubled = "ls".to_string();
    for _ in 0..12 {
        doubled = format!("sh -c \"$(eval \"{doubled}\"; {doubled})\"");
        if doubled.len() > 200_000 {
            break;
        }
    }
    let n = 20_000;
    for c in [
        doubled,
        "$(".repeat(n),
        "${".repeat(n),
        "(".repeat(n),
        "{ ".repeat(n),
        "`".repeat(n + 1),
        "'\"".repeat(n),
        "\\".repeat(n + 1),
        "# ".repeat(n),
        "<<a ".repeat(n),
        "<<a\n".repeat(n),
        "$(<<a\n".repeat(n),
        "env ".repeat(n),
        "eval ".repeat(n),
        "sh -c ".repeat(n),
        "a=(".repeat(n),
        format!("find . {}", "-exec a ".repeat(n)),
        "echo 'a' | sh | ".repeat(n),
        "é\u{201c}\u{1f600}".repeat(n),
    ] {
        let _ = p.decide("run_shell", Kind::Shell, &c);
        let _ = elevates(&c);
        let _ = p.always_text("run_shell", Kind::Shell, &c);
    }
    // Long and ordinary: a file of many lines written by a command is read whole, and let by.
    let lines = "let value = compute(first, second); // it's fine\n".repeat(8_000);
    assert!(!refused(&p, &format!("cat > a.rs <<'EOF'\n{lines}EOF\nls")));
    assert!(refused(&p, &format!("cat > a.rs <<'EOF'\n{lines}EOF\nenv rm x")));
}

/// What a second look found still passing: each is an ordinary way to write it, or one step from it.
#[test]
fn a_deny_rule_sees_the_program_past_the_less_common_ways_to_start_it() {
    check(
        "run_shell(rm *)",
        &[
            // A flag's joined value that holds an `S` is no `-S`.
            "env -uSHELL rm x",
            "env -uPS1 rm x",
            "env -C/Srv rm x",
            "env -u X -S 'A=1 rm x'",
            "env -S 'rm\\_x'",
            "env --chdir a rm x",
            "time A=1 rm x",
            "time ! rm x",
            "time if rm x; then ls; fi",
            "for f do rm $f; done",
            "eval -- rm x",
            "su -c'env rm x' root",
            "su -s/bin/csh -c 'env rm x'",
            "sg wheel 'env rm x'",
            "sg wheel -c 'env rm x'",
            "setpriv --reuid 1000 rm x",
            "chroot --userspec a:b / rm x",
            "numactl --membind 0 rm x",
            "systemd-run --user --slice a rm x",
            "parallel 'cd a; rm {}' ::: b",
            "tcsh -c 'env rm x'",
            "{fd}>log rm x",
            "exec {fd}>log rm x",
            "bash <(echo 'env rm x')",
            "source <(echo 'env rm x')",
            ". /dev/stdin <<< 'env rm x'",
            "source /dev/stdin <<EOF\nenv rm x\nEOF",
            "(echo 'env rm x') | sh",
            "echo 'env rm x' | tee a | sh",
            "rm${IFS}x",
            "rm$IFS-rf$IFS/",
            "fd . -Hx rm",
            "fd . --exec=rm",
            "script -q /dev/null rm x",
            "ls | entr rm x",
            "xvfb-run -s '-screen 0' rm x",
            "start rm x",
            "start \"\" /b rm x",
            "Start-Process rm x",
            "if exist x rm y",
            "if /i not a==b rm y",
            "echo it's & env rm x",
            "cmd /c \"echo it's & rm x\"",
            "cmd /c \"dir a\\ & env rm x\"",
        ],
        true,
    );
    check("run_shell(del *)", &["del/q x", "cmd /c DEL/F/Q x"], true);
}

#[test]
fn a_quote_that_opens_nothing_hides_no_later_command() {
    check(
        "run_shell(rm *)",
        &[
            "echo \"${a:-it's}\" ; env rm x",
            "echo ${a:-it\\'s} ; env rm x",
            "((1)) <<A\nit's\nA\nenv rm x",
            "cat <<$'A'\nA\nenv rm x\n$A",
            "cat <<\"A\\\"\"\nx\nA\"\nenv rm x",
            "echo $(case a in a) env rm x;; esac)",
            "echo $(case a in (a) echo b;; b) echo c;; esac) ; env rm x",
            "echo $(echo case) ; env rm x",
            "echo $(case a in a) echo b;; esac; echo ')') ; env rm x",
        ],
        true,
    );
    check(
        "run_shell(rm *)",
        &[
            "echo \"$(case a in a) echo 'rm x';; esac)\"",
            "echo \"${a:-it's}\" 'env rm x'",
            "if [ rm = x ]; then ls; fi",
            "git commit -m 'a & rm x'",
            "sg -p 'rm x' src",
            "npm start rm x",
            "echo 'a | rm x' \"it's & rm x\"",
        ],
        false,
    );
}

/// The root check shares the wrappers and `env -S`.
#[test]
fn the_check_for_root_sees_past_them_too() {
    for c in ["env -S'sudo x'", "env -iS 'sudo x'", "time A=1 sudo x", "time ! sudo x", "script -q /dev/null sudo x"] {
        assert!(elevates(c), "{c}");
    }
    assert!(!elevates("env -uSHELL ls") && !elevates("time ls sudo"));
}

#[test]
fn cmd_exe_parts_a_line_where_single_quotes_and_backslashes_mean_nothing() {
    use super::super::words::cmd_parts;
    assert_eq!(cmd_parts("echo it's & rm x"), ["echo it's ", " rm x"]);
    assert_eq!(cmd_parts(r#"dir "C:\a\" && rm x | more"#), [r#"dir "C:\a\" "#, " rm x ", " more"]);
    assert_eq!(cmd_parts(r#"echo "a & b" ^& c"#), [r#"echo "a & b" ^& c"#]);
}

#[test]
fn always_for_two_words_leaves_out_what_later_words_turn_into_something_else() {
    for (said, other) in [
        ("git diff a", "git diff --output=b"),
        ("git log", "git log --outp b"),
        ("git fetch origin", "git fetch --upload-pack=evil origin"),
        ("git branch", "git branch -D main"),
        ("git checkout main", "git checkout -- ."),
        ("git stash list", "git stash clear"),
        ("git push origin a", "git push --force origin a"),
        ("cargo build", "cargo build --config build.rustc=evil"),
        ("make test", "make test SHELL=evil"),
        ("go test ./...", "go test ./... -exec evil"),
        ("npm test", "npm test --script-shell=evil"),
        ("docker volume ls", "docker volume rm a"),
        ("gh pr view", "gh pr merge"),
        ("man a", "man a -P evil"),
        ("uniq a", "uniq a b"),
        ("/bin/r? a", "/bin/r? a b"),
        ("git $A", "git $A b"),
    ] {
        let p = Policy::new(Mode::Ask, Rules::default());
        p.remember("run_shell", Kind::Shell, said);
        assert_eq!(p.decide("run_shell", Kind::Shell, other), Decision::Ask, "always for {said:?} covers {other:?}");
        assert_eq!(p.decide("run_shell", Kind::Shell, said), Decision::Run, "{said}");
    }
}

/// Each of these took from ten seconds to over half a minute, for one command of 40 to 80 KB.
#[test]
fn many_here_documents_or_braces_on_a_line_are_read_in_bounded_work() {
    let p = denying("run_shell(rm *)");
    let n = 10_000;
    for c in [
        format!("{}\n{}", "<<a ".repeat(n), "a\n".repeat(n)),
        format!("cat {}\n{}", "<<a ".repeat(n), "x\na\n".repeat(n)),
        "{ a ".repeat(n),
        format!("$({}", ";case".repeat(n)),
        format!("$({}", " ".repeat(n) + &"case ".repeat(n)),
        "if ".repeat(n),
        "env -u ".repeat(n),
        "$IFS".repeat(n),
        "start ".repeat(n),
        format!("cmd /c {}", "a&".repeat(n)),
    ] {
        let _ = p.decide("run_shell", Kind::Shell, &c);
    }
}
