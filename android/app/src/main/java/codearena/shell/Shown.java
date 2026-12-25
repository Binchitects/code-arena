package codearena.shell;

/**
 * What of the shell's own stands over the page, and the shell's own rule for a yes: the keystore's key "yes" is used
 * only when the person pressed Allow on the question's sheet that is open now, and once for each press. The engine can
 * ask for a signature at any time; this does not depend on it. Called from the main thread and the engine's.
 */
final class Shown {
    enum What {
        /** The page alone. */
        NOTHING,
        /** Pairing's fields: the code is read or pasted. */
        FORM,
        CAMERA,
        SHEET,
        /** The six digits, and how the pairing ended. */
        DIGITS
    }

    private What what = What.NOTHING;

    /** The number of the sheet that is open; 0: none. */
    private long sheet;

    private boolean question;

    /** The question's sheet Allow was pressed on and nothing was signed for yet; 0: none. */
    private long allowed;

    synchronized What what() {
        return what;
    }

    /** The open sheet's number, or 0. */
    synchronized long open() {
        return sheet;
    }

    /** Another of the shell's screens, or the page: a sheet that was open is not any more. */
    synchronized void go(What to) {
        what = to;
        sheet = 0;
        allowed = 0;
    }

    /** A sheet is drawn, in the place of what was there. Pairing's is no question: it is signed by the key "who". */
    synchronized void sheet(long number, boolean question) {
        go(What.SHEET);
        sheet = number;
        this.question = question;
    }

    /** The engine says that a sheet is over; whether it was the open one, which is then closed. */
    synchronized boolean end(long number) {
        if (number == 0 || number != sheet) return false;
        go(What.NOTHING);
        return true;
    }

    /** The person pressed "allow", "deny" or "close" on sheet number; whether that sheet is open, and it is to be said. */
    synchronized boolean press(long number, String press) {
        if (number == 0 || number != sheet) return false;
        allowed = 0;
        if (press.equals("allow")) {
            if (question) allowed = number;
        } else if (!question || press.equals("close")) {
            // A question that was denied stays open until the engine says how it went.
            go(What.NOTHING);
        }
        return true;
    }

    /** Whether the key "yes" may be used for sheet number, once. */
    synchronized boolean take(long number) {
        boolean may = number != 0 && number == allowed && number == sheet;
        if (may) allowed = 0;
        return may;
    }

    /** Back, one step: -1 when that is the page's own; else the number of the sheet it closed, or 0. */
    synchronized long back() {
        if (what == What.NOTHING) return -1;
        long closed = sheet;
        go(what == What.CAMERA ? What.FORM : What.NOTHING);
        return closed;
    }
}
