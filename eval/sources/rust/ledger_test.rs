use sample::ledger::{Ledger, Refused};

fn ledger() -> Ledger {
    let mut l = Ledger::default();
    l.put_in("ann", 500).unwrap();
    l.put_in("bob", 200).unwrap();
    l
}

#[test]
fn a_transfer_moves_what_is_there() {
    let mut l = ledger();
    assert_eq!(l.transfer("ann", "bob", 150), Ok(()));
    assert_eq!((l.balance("ann"), l.balance("bob"), l.balance("cy")), (350, 350, 0));
    assert_eq!((l.total(), l.moves()), (700, 3));
}

#[test]
fn all_of_it_may_be_moved() {
    let mut l = ledger();
    assert_eq!(l.transfer("bob", "ann", 200), Ok(()));
    assert_eq!(l.open(), ["ann"]);
}

#[test]
fn a_refused_transfer_changes_nothing() {
    let mut l = ledger();
    assert_eq!(l.transfer("bob", "ann", 250), Err(Refused::NotEnough { missing: 50 }));
    assert_eq!(l.transfer("bob", "ann", 0), Err(Refused::NotPositive));
    assert_eq!(l.put_in("bob", 0), Err(Refused::NotPositive));
    assert_eq!(l.put_in("bob", 1), Ok(()));
    assert_eq!(l.transfer("bob", "ann", 1), Ok(()));
    assert_eq!((l.balance("ann"), l.balance("bob"), l.moves()), (501, 200, 4));
}
