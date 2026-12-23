use super::*;
use crate::Owner;

/// The session's turn at `seq`.
fn at(seq: i64) -> Owner {
    Owner::Session(Some(seq))
}

#[test]
fn files_go_back_as_they_were_before_the_turn() {
    let d = tempfile::tempdir().expect("temp");
    let a = d.path().join("a.txt");
    let made = d.path().join("made.txt");
    std::fs::write(&a, "one").expect("w");
    let c = Checkpoints::default();
    c.begin(0);
    c.before_write(&a, &at(0));
    std::fs::write(&a, "two").expect("w");
    c.before_write(&a, &at(0));
    std::fs::write(&a, "three").expect("w");
    c.begin(4);
    c.before_write(&a, &at(4));
    std::fs::write(&a, "four").expect("w");
    c.before_write(&made, &at(4));
    std::fs::write(&made, "new").expect("w");
    assert_eq!(c.preview(4), vec![(a.clone(), false), (made.clone(), true)]);
    // What the changes are compared with: a.txt as before the first turn, made.txt as not there.
    assert_eq!(c.originals(), vec![(a.clone(), Some(b"one".to_vec())), (made.clone(), None)]);
    assert_eq!(c.before_turn(4), vec![(a.clone(), Some(b"three".to_vec())), (made.clone(), None)]);
    let r = c.rewind(4);
    assert_eq!(std::fs::read_to_string(&a).expect("r"), "three");
    assert!(!made.exists());
    assert_eq!((r.put_back.len(), r.removed.len()), (1, 1));
    assert!(!c.has(4) && c.has(0));
    c.rewind(0);
    assert_eq!(std::fs::read_to_string(&a).expect("r"), "one");
}

#[test]
fn a_step_and_those_begun_after_it_are_undone() {
    let d = tempfile::tempdir().expect("temp");
    let a = d.path().join("a.txt");
    std::fs::write(&a, "start").expect("w");
    let c = Checkpoints::default();
    c.begin(0);
    c.begin_step(1);
    c.before_write(&a, &at(0));
    std::fs::write(&a, "step 1").expect("w");
    c.begin_step(2);
    let b = d.path().join("b.txt");
    c.before_write(&b, &at(0));
    std::fs::write(&b, "made in step 2").expect("w");
    c.before_write(&a, &at(0));
    std::fs::write(&a, "step 2").expect("w");
    assert_eq!(c.steps(), vec![1, 2]);
    let (steps, r) = c.undo_step(2, Changed::PutBack).expect("begun");
    assert_eq!(steps, vec![2]);
    assert_eq!(std::fs::read_to_string(&a).expect("r"), "step 1");
    assert!(!b.exists() && r.removed.len() == 1);
    let (steps, _) = c.undo_step(1, Changed::PutBack).expect("begun");
    assert_eq!(steps, vec![1]);
    assert_eq!(std::fs::read_to_string(&a).expect("r"), "start");
    assert!(c.undo_step(1, Changed::PutBack).is_none());
}

#[test]
fn an_accepted_file_is_compared_with_what_it_held_then_and_a_revert_puts_it_back_so() {
    let d = tempfile::tempdir().expect("temp");
    let a = d.path().join("a.txt");
    let made = d.path().join("made.txt");
    std::fs::write(&a, "one").expect("w");
    let c = Checkpoints::default();
    c.begin(0);
    c.before_write(&a, &at(0));
    std::fs::write(&a, "two").expect("w");
    c.before_write(&made, &at(0));
    std::fs::write(&made, "new").expect("w");
    assert!(c.accept(&a));
    assert_eq!(c.original(&a), Some(Some(b"two".to_vec())));
    assert!(!c.accept(&d.path().join("never.txt")), "a file the agent did not write is not accepted");
    // Written again: a change from the accepted text, which a revert goes back to.
    c.begin(2);
    c.before_write(&a, &at(2));
    std::fs::write(&a, "three").expect("w");
    let r = c.revert(&a).expect("written");
    assert_eq!((std::fs::read_to_string(&a).expect("r"), r.put_back.len()), ("two".into(), 1));
    // A file the agent made goes when reverted.
    assert_eq!(c.revert(&made).map(|r| r.removed.len()), Some(1));
    assert!(!made.exists());
    // Part accepted: compared with the text given.
    assert!(c.set_original(&a, Some(b"half".to_vec())));
    assert_eq!(c.original(&a), Some(Some(b"half".to_vec())));
    // The rewind still puts the file back as it was before the turn, and forgets what was accepted of it.
    c.rewind(0);
    assert_eq!(std::fs::read_to_string(&a).expect("r"), "one");
    assert_eq!(c.original(&a), None);
}

#[test]
fn accept_all_leaves_no_change() {
    let d = tempfile::tempdir().expect("temp");
    let (a, b) = (d.path().join("a.txt"), d.path().join("b.txt"));
    std::fs::write(&a, "one").expect("w");
    let c = Checkpoints::default();
    c.begin(0);
    for p in [&a, &b] {
        c.before_write(p, &at(0));
        std::fs::write(p, "changed").expect("w");
    }
    c.accept_all();
    assert!(c.originals().iter().all(|(p, before)| std::fs::read(p).ok() == *before));
}

#[test]
fn what_a_background_task_wrote_is_no_turns_to_rewind_but_is_among_the_changes() {
    let d = tempfile::tempdir().expect("temp");
    let (mine, its) = (d.path().join("mine.txt"), d.path().join("its.txt"));
    std::fs::write(&mine, "one").expect("w");
    let c = Checkpoints::default();
    c.begin(3);
    let task = Owner::Apart("task 1".into());
    c.before_write(&its, &task);
    std::fs::write(&its, "the task's").expect("w");
    // The turn's sub-agent writes for the turn.
    c.before_write(&mine, &Owner::Turn(3));
    std::fs::write(&mine, "two").expect("w");
    assert_eq!(c.preview(0), vec![(mine.clone(), false)]);
    assert_eq!(c.originals(), vec![(its.clone(), None), (mine.clone(), Some(b"one".to_vec()))]);
    c.rewind(0);
    assert_eq!(std::fs::read_to_string(&mine).expect("r"), "one");
    assert_eq!(std::fs::read_to_string(&its).expect("r"), "the task's", "a rewind leaves the task's edit");
    // Still a change of the agent's, to accept or revert.
    assert!(c.accept(&its));
    std::fs::write(&its, "again").expect("w");
    assert_eq!(c.revert(&its).map(|r| r.put_back.len()), Some(1));
    assert_eq!(std::fs::read_to_string(&its).expect("r"), "the task's");

    // One file both write, the task first: what it held first is the task's copy, and a rewind of the turn
    // keeps the task's edit, still a change.
    let f = d.path().join("both.txt");
    std::fs::write(&f, "A").expect("w");
    let c = Checkpoints::default();
    c.begin(5);
    c.before_write(&f, &task);
    std::fs::write(&f, "B").expect("w");
    c.before_write(&f, &at(5));
    std::fs::write(&f, "C").expect("w");
    assert_eq!(c.original(&f), Some(Some(b"A".to_vec())));
    c.rewind(5);
    assert_eq!(std::fs::read_to_string(&f).expect("r"), "B");
    assert_eq!(c.original(&f), Some(Some(b"A".to_vec())), "the task's change is the agent's still");
    c.revert(&f);
    assert_eq!(std::fs::read_to_string(&f).expect("r"), "A");

    // The turn first: the rewind puts the file back as it was before the turn, the task's later edit with it,
    // and no copy of the task's is left to show a change nobody has.
    std::fs::write(&f, "A").expect("w");
    let c = Checkpoints::default();
    c.begin(5);
    c.before_write(&f, &at(5));
    std::fs::write(&f, "B").expect("w");
    c.before_write(&f, &task);
    std::fs::write(&f, "C").expect("w");
    assert_eq!(c.original(&f), Some(Some(b"A".to_vec())));
    c.rewind(5);
    assert_eq!(std::fs::read_to_string(&f).expect("r"), "A");
    assert_eq!(c.original(&f), None, "no change is left");
    // The task writes it again: a change from what it holds now.
    c.before_write(&f, &task);
    std::fs::write(&f, "D").expect("w");
    assert_eq!(c.original(&f), Some(Some(b"A".to_vec())));
}

/// A store in memory that outlives the copies kept in it, as a session's does.
#[derive(Default)]
struct Shelf {
    kept: Mutex<Loaded>,
    files: Mutex<BTreeMap<String, Vec<u8>>>,
}

impl Keep for Shelf {
    fn load(&self) -> Option<Loaded> {
        self.kept.lock().ok().map(|k| k.clone())
    }
    fn save(&self, changes: &[Change<'_>]) {
        let mut k = self.kept.lock().expect("kept");
        for c in changes {
            match c {
                Change::Turn(t) => k.turns.push(*t),
                Change::NoTurn(t) => {
                    k.turns.retain(|x| x != t);
                    k.copies.retain(|c| c.slot != Slot::Turn(*t));
                }
                Change::Copy { slot, path, place, theirs, before } => {
                    let before = match before {
                        Given::NotThere => Stored::NotThere,
                        Given::Not(why) => Stored::Not(*why),
                        Given::Bytes(b, s) => {
                            let name = format!("{:x}", s.hash);
                            self.files.lock().expect("files").insert(name.clone(), b.to_vec());
                            Stored::Kept(name, *s)
                        }
                    };
                    k.copies.retain(|c| (c.slot, c.path.as_path()) != (*slot, *path));
                    k.copies.push(StoredCopy {
                        slot: *slot,
                        path: path.to_path_buf(),
                        place: *place,
                        theirs: *theirs,
                        before,
                    });
                }
                Change::Theirs { slot, path, theirs } => {
                    for c in k.copies.iter_mut().filter(|c| (c.slot, c.path.as_path()) == (*slot, *path)) {
                        c.theirs = *theirs;
                    }
                }
                Change::NoCopy { slot, path } => k.copies.retain(|c| (c.slot, c.path.as_path()) != (*slot, *path)),
                Change::Left { path, stamp } => {
                    k.left.retain(|(p, _)| p != path);
                    k.left.push((path.to_path_buf(), *stamp));
                }
                Change::NoLeft { path } => k.left.retain(|(p, _)| p != path),
            }
        }
    }
    fn read(&self, name: &str) -> Option<Vec<u8>> {
        self.files.lock().ok()?.get(name).cloned()
    }
    fn there(&self, name: &str, len: u64) -> bool {
        self.files.lock().is_ok_and(|f| f.get(name).is_some_and(|b| b.len() as u64 == len))
    }
}

/// The agent's write of a file, as its tools make it.
fn writes(c: &Checkpoints, path: &Path, owner: &Owner, text: &str) {
    c.before_write(path, owner);
    std::fs::write(path, text).expect("w");
    c.wrote(path);
}

fn run(shelf: &Arc<Shelf>) -> Checkpoints {
    let c = Checkpoints::default();
    c.keep_in(shelf.clone());
    c
}

fn text(p: &Path) -> String {
    std::fs::read_to_string(p).expect("r")
}

#[test]
fn a_later_run_puts_the_files_back_and_knows_what_was_accepted() {
    let d = tempfile::tempdir().expect("temp");
    let (a, made, ok) = (d.path().join("a.txt"), d.path().join("made.txt"), d.path().join("ok.txt"));
    std::fs::write(&a, "one").expect("w");
    std::fs::write(&ok, "before").expect("w");
    let shelf = Arc::new(Shelf::default());
    let c = run(&shelf);
    c.begin(0);
    writes(&c, &a, &at(0), "two");
    writes(&c, &ok, &at(0), "accepted");
    assert!(c.accept(&ok));
    c.begin(4);
    writes(&c, &a, &at(4), "three");
    writes(&c, &made, &at(4), "new");
    drop(c);

    let c = run(&shelf);
    assert!(c.has(0) && c.has(4));
    assert_eq!(c.original(&ok), Some(Some(b"accepted".to_vec())));
    let would: Vec<(PathBuf, bool, bool)> = c.would(4).into_iter().map(|w| (w.path, w.removed, w.changed)).collect();
    assert_eq!(would, vec![(a.clone(), false, false), (made.clone(), true, false)]);
    let r = c.rewind_with(4, Changed::Keep);
    assert_eq!((text(&a), made.exists(), r.kept.len()), ("two".into(), false, 0));
    drop(c);

    // What went back is gone from the store too; the rest is still there.
    let c = run(&shelf);
    assert!(c.has(0) && !c.has(4));
    c.rewind_with(0, Changed::Keep);
    assert_eq!((text(&a), text(&ok)), ("one".into(), "before".into()));
    assert!(run(&shelf).written().is_empty());
}

#[test]
fn a_file_changed_since_the_agent_wrote_it_is_kept_unless_it_is_to_go_back_too() {
    let d = tempfile::tempdir().expect("temp");
    let (mine, its) = (d.path().join("mine.txt"), d.path().join("its.txt"));
    for p in [&mine, &its] {
        std::fs::write(p, "start").expect("w");
    }
    let shelf = Arc::new(Shelf::default());
    let c = run(&shelf);
    c.begin(2);
    writes(&c, &mine, &at(2), "agent");
    writes(&c, &its, &at(2), "agent");
    std::fs::write(&mine, "agent, and the person").expect("w");
    // In a later run as in this one.
    let c = run(&shelf);
    let changed: Vec<bool> = c.would(2).iter().map(|w| w.changed).collect();
    assert_eq!(changed, [false, true], "its.txt, then mine.txt");
    let r = c.rewind_with(2, Changed::Keep);
    assert_eq!(r.kept, vec![mine.clone()]);
    assert_eq!((text(&mine), text(&its)), ("agent, and the person".into(), "start".into()));
    // Asked again, to put it back all the same: its copy was not let go.
    let c = run(&shelf);
    assert!(c.has(2));
    let r = c.rewind_with(2, Changed::PutBack);
    assert_eq!((r.put_back, text(&mine)), (vec![mine], "start".into()));
    assert!(!c.has(2));
}

#[test]
fn a_change_of_the_persons_the_agent_wrote_over_is_told_when_going_back_would_lose_it() {
    let d = tempfile::tempdir().expect("temp");
    let a = d.path().join("a.txt");
    std::fs::write(&a, "start").expect("w");
    let shelf = Arc::new(Shelf::default());
    let c = run(&shelf);
    c.begin(2);
    writes(&c, &a, &at(2), "agent");
    std::fs::write(&a, "agent, and the person").expect("w");
    c.begin(6);
    writes(&c, &a, &at(6), "agent, and the person, and the agent");
    let c = run(&shelf);
    assert!(!c.would(6)[0].changed, "the person's text is what it goes back to");
    assert!(c.would(2)[0].changed, "the person's text would be lost");
    assert_eq!(c.rewind_with(2, Changed::Keep).kept.len(), 1);
    c.rewind_with(6, Changed::Keep);
    assert_eq!(text(&a), "agent, and the person");
    // Within one turn as well.
    writes(&c, &a, &at(6), "agent again");
    std::fs::write(&a, "the person again").expect("w");
    writes(&c, &a, &at(6), "agent once more");
    assert!(run(&shelf).would(6)[0].changed);
}

#[test]
fn what_may_hold_a_secret_and_what_is_too_big_go_back_in_this_run_only_and_a_later_one_says_why_not() {
    let d = tempfile::tempdir().expect("temp");
    let (env, big) = (d.path().join(".env"), d.path().join("big.bin"));
    std::fs::write(&env, "PASSWORD=hunter2").expect("w");
    std::fs::write(&big, vec![7u8; MOST_KEPT + 1]).expect("w");
    let shelf = Arc::new(Shelf::default());
    let c = run(&shelf);
    c.begin(1);
    writes(&c, &env, &at(1), "PASSWORD=changed");
    writes(&c, &big, &at(1), "small");
    assert!(shelf.files.lock().expect("files").is_empty(), "neither is on the disk");
    let names: Vec<PathBuf> = shelf.kept.lock().expect("kept").left.iter().map(|(p, _)| p.clone()).collect();
    assert_eq!(names, vec![big.clone()], "nor what the secret one hashes to");
    let later = run(&shelf);
    let lost: Vec<Option<Why>> = later.would(1).into_iter().map(|w| w.lost).collect();
    assert_eq!(lost, [Some(Why::Secret), Some(Why::Big)]);
    assert!(later.would(1).iter().all(|w| !w.changed) && later.rewind_with(1, Changed::Keep).kept.is_empty());
    let r = later.rewind(1);
    assert!(r.failed.len() == 2 && r.put_back.is_empty(), "{r:?}");
    assert_eq!(text(&env), "PASSWORD=changed", "left as it is, never emptied");
    // The run that took them puts them back.
    assert_eq!(c.rewind(1).put_back.len(), 2);
    assert_eq!(text(&env), "PASSWORD=hunter2");
}

#[test]
fn a_copy_that_is_cut_or_gone_is_never_put_back() {
    let d = tempfile::tempdir().expect("temp");
    let a = d.path().join("a.txt");
    std::fs::write(&a, "the whole of it").expect("w");
    let shelf = Arc::new(Shelf::default());
    let c = run(&shelf);
    c.begin(1);
    writes(&c, &a, &at(1), "agent");
    let c = run(&shelf);
    for b in shelf.files.lock().expect("files").values_mut() {
        b[0] = b'T';
    }
    let r = c.rewind(1);
    assert_eq!((r.failed.len(), text(&a)), (1, "agent".into()));
    shelf.files.lock().expect("files").clear();
    assert_eq!(c.would(1)[0].lost, Some(Why::Gone));
    assert!(c.originals().is_empty(), "no change is shown against a copy that is not there");
    assert_eq!(c.written(), vec![a]);
}

#[test]
fn turns_cut_from_the_conversation_leave_their_copies_to_the_turn_before_them() {
    let d = tempfile::tempdir().expect("temp");
    let (a, b) = (d.path().join("a.txt"), d.path().join("b.txt"));
    std::fs::write(&a, "a0").expect("w");
    std::fs::write(&b, "b0").expect("w");
    let c = Checkpoints::default();
    c.begin(0);
    writes(&c, &a, &at(0), "a1");
    c.begin(4);
    writes(&c, &a, &at(4), "a2");
    writes(&c, &b, &at(4), "b2");
    c.keep_turns(|t| t < 4);
    // A new question at the same place: going back to before it leaves what the cut turns wrote.
    c.begin(4);
    writes(&c, &b, &at(4), "b3");
    c.rewind_with(4, Changed::Keep);
    assert_eq!((text(&a), text(&b)), ("a2".into(), "b2".into()));
    c.rewind_with(0, Changed::Keep);
    assert_eq!((text(&a), text(&b)), ("a0".into(), "b0".into()));
    // With no turn before them they are among the agent's changes still.
    c.begin(0);
    writes(&c, &a, &at(0), "again");
    c.keep_turns(|_| false);
    assert!(!c.has(0));
    assert_eq!(c.original(&a), Some(Some(b"a0".to_vec())));
}

#[test]
fn a_step_leaves_a_file_the_person_changed_and_can_be_undone_once_more() {
    let d = tempfile::tempdir().expect("temp");
    let a = d.path().join("a.txt");
    std::fs::write(&a, "start").expect("w");
    let c = Checkpoints::default();
    c.begin(0);
    c.begin_step(1);
    writes(&c, &a, &at(0), "step 1");
    std::fs::write(&a, "the person").expect("w");
    let (_, r) = c.undo_step(1, Changed::Keep).expect("begun");
    assert_eq!((r.kept.len(), text(&a)), (1, "the person".into()));
    c.undo_step(1, Changed::PutBack).expect("still there");
    assert_eq!(text(&a), "start");
}

#[test]
fn a_file_that_could_not_be_put_back_can_be_asked_for_again() {
    let d = tempfile::tempdir().expect("temp");
    let a = d.path().join("sub/a.txt");
    std::fs::create_dir(d.path().join("sub")).expect("dir");
    std::fs::write(&a, "start").expect("w");
    let c = Checkpoints::default();
    c.begin(0);
    writes(&c, &a, &at(0), "agent");
    // A folder has taken its place.
    std::fs::remove_file(&a).expect("rm");
    std::fs::create_dir(&a).expect("dir");
    assert_eq!(c.rewind(0).failed.len(), 1);
    std::fs::remove_dir(&a).expect("rmdir");
    assert!(c.has(0));
    assert_eq!(c.rewind(0).put_back.len(), 1);
    assert_eq!(text(&a), "start");
}

#[cfg(unix)]
#[test]
fn a_link_put_in_a_files_place_or_on_its_way_never_leads_a_rewind_to_another_file() {
    let d = tempfile::tempdir().expect("temp");
    let top = d.path().canonicalize().expect("real");
    let (w, away) = (top.join("w"), top.join("away"));
    for p in [&w, &w.join("sub"), &away] {
        std::fs::create_dir(p).expect("dir");
    }
    let (a, b, theirs) = (w.join("a.txt"), w.join("sub/b.txt"), away.join("b.txt"));
    for p in [&a, &b, &theirs] {
        std::fs::write(p, "before").expect("w");
    }
    let shelf = Arc::new(Shelf::default());
    let c = run(&shelf);
    c.stay_in(&ca_workspace::Workspace::open(&w, &[]).expect("workspace"));
    c.begin(0);
    writes(&c, &a, &at(0), "agent");
    writes(&c, &b, &at(0), "agent");
    // A command puts links there, to files outside that hold what the agent left.
    std::fs::write(&theirs, "agent").expect("w");
    std::fs::remove_file(&a).expect("rm");
    std::fs::rename(w.join("sub"), w.join("old")).expect("moved");
    std::os::unix::fs::symlink(&theirs, &a).expect("link");
    std::os::unix::fs::symlink(&away, w.join("sub")).expect("link");
    assert!(c.would(0).iter().all(|w| w.changed), "{:?}", c.would(0));
    assert_eq!(c.rewind_with(0, Changed::Keep).kept.len(), 2);
    let r = c.rewind_with(0, Changed::PutBack);
    assert_eq!((r.put_back, r.failed.len()), (vec![a.clone()], 1), "the one behind a link is told");
    assert_eq!((text(&theirs), text(&a)), ("agent".into(), "before".into()), "nothing outside is written");
    assert!(std::fs::symlink_metadata(&a).expect("meta").is_file());
}

#[cfg(unix)]
#[test]
fn a_file_written_through_the_persons_own_link_goes_back_where_it_is() {
    let d = tempfile::tempdir().expect("temp");
    let top = d.path().canonicalize().expect("real");
    let (w, notes) = (top.join("w"), top.join("notes"));
    std::fs::create_dir(&w).expect("dir");
    std::fs::create_dir(&notes).expect("dir");
    std::fs::write(notes.join("n.md"), "before").expect("w");
    std::os::unix::fs::symlink(&notes, w.join("notes")).expect("link");
    std::os::unix::fs::symlink(notes.join("n.md"), w.join("n.md")).expect("link");
    let c = Checkpoints::default();
    c.stay_in(&ca_workspace::Workspace::open(&w, &[]).expect("workspace"));
    for linked in [w.join("notes/n.md"), w.join("n.md")] {
        c.begin(0);
        writes(&c, &linked, &at(0), "agent");
        assert!(c.as_left(&linked));
        let r = c.rewind_with(0, Changed::Keep);
        assert_eq!((r.put_back.len(), text(&linked)), (1, "before".into()), "{r:?}");
    }
    assert!(std::fs::symlink_metadata(w.join("n.md")).expect("meta").file_type().is_symlink());
}

#[test]
fn a_store_that_could_not_be_read_is_not_written_over() {
    /// One whose copies cannot be read now, as when another program holds the store.
    #[derive(Default)]
    struct Busy(Shelf);
    impl Keep for Busy {
        fn load(&self) -> Option<Loaded> {
            None
        }
        fn save(&self, changes: &[Change<'_>]) {
            self.0.save(changes);
        }
        fn read(&self, name: &str) -> Option<Vec<u8>> {
            self.0.read(name)
        }
        fn there(&self, name: &str, len: u64) -> bool {
            self.0.there(name, len)
        }
    }
    let d = tempfile::tempdir().expect("temp");
    let a = d.path().join("a.txt");
    std::fs::write(&a, "one").expect("w");
    let busy = Arc::new(Busy::default());
    let c = Checkpoints::default();
    c.keep_in(busy.clone());
    c.begin(0);
    writes(&c, &a, &at(0), "two");
    assert_eq!(busy.0.kept.lock().expect("kept").clone(), Loaded::default());
    assert_eq!((c.rewind_with(0, Changed::Keep).put_back.len(), text(&a)), (1, "one".into()), "this run's go back");
}
