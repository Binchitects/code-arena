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
        DIGITS,
        /** Signing in to Arena. */
        ARENA,
        SETTINGS,
        /** The way to the Arena that is signed in to. */
        CONNECTION,
        /** A certificate is pasted, for one of the two before. */
        PASTE,
        /** One is looked at. */
        CERT,
        ABOUT,
        LICENCES
    }

    private What what = What.NOTHING;

    /** Where Back leads from a screen that the settings opened. */
    private What under = What.NOTHING;

    /** What a certificate is pasted or looked at for: ARENA or CONNECTION. */
    private What wants = What.ARENA;

    /** The number of the sheet that is open; 0: none. */
    private long sheet;

    private boolean question;

    /** What the open sheet asks. */
    private String words = "";

    /** The question's sheet Allow was pressed on and nothing was signed for yet; 0: none. */
    private long allowed;

    /** The sheet the person closed last: what was on its way for it opens nothing. No other sheet has its number. */
    private long closed;

    /** The digits that are drawn are of a pairing that goes on. */
    private boolean pairs;

    /** The person closed the digits: what is still said of a pairing is passed over until the next code is read. */
    private boolean passes;

    synchronized What what() {
        return what;
    }

    /** The open sheet's number, or 0. */
    synchronized long open() {
        return sheet;
    }

    synchronized boolean isQuestion() {
        return what == What.SHEET && question;
    }

    /** Whether what stands there is for nobody's picture: a code, the digits, a password, a certificate's number. */
    synchronized boolean isSecret() {
        switch (what) {
            case FORM:
            case CAMERA:
            case DIGITS:
            case ARENA:
            // A private key may be pasted by mistake, and a certificate's number is compared.
            case PASTE:
            case CERT:
                return true;
            case SHEET:
                return !question;
            default:
                return false;
        }
    }

    /** Whether that screen is there, or one that was opened from it for a certificate. */
    synchronized boolean isIn(What screen) {
        return what == screen || (isForCert(what) && wants == screen);
    }

    private static boolean isForCert(What what) {
        return what == What.PASTE || what == What.CERT;
    }

    synchronized boolean isForCert() {
        return isForCert(what);
    }

    /** A certificate is pasted or looked at, for the screen that is there; whether there is one that wants it. */
    synchronized boolean cert(What to) {
        if (what == What.ARENA || what == What.CONNECTION) wants = what;
        if (!isIn(What.ARENA) && !isIn(What.CONNECTION)) return false;
        what = to;
        return true;
    }

    /** Another of the shell's screens, or the page: a sheet that was open is not any more. */
    synchronized void go(What to) {
        if (to == What.NOTHING || to == What.SETTINGS || what == What.NOTHING) {
            under = What.NOTHING;
        } else if (what == What.SETTINGS) {
            under = What.SETTINGS;
        }
        what = to;
        sheet = 0;
        words = "";
        allowed = 0;
        pairs = false;
    }

    /**
     * A sheet is drawn, in the place of what was there. Pairing's is no question: it is signed by the key "who". The
     * sheet that is open, said again with another state, keeps the press; one that asks something else under the same
     * number does not, and neither does one whose question is settled (over). Whether it is drawn: one that the person
     * closed is not.
     */
    synchronized boolean sheet(long number, boolean question, String words, boolean over) {
        if (number != 0 && number == closed) return false;
        boolean same = number != 0 && number == sheet && question == this.question && words.equals(this.words);
        long pressed = same && !over ? allowed : 0;
        go(What.SHEET);
        sheet = number;
        this.question = question;
        this.words = words;
        allowed = pressed;
        return true;
    }

    /** Whether the person closed the sheet of that number: what is still said of it changes nothing that stands there. */
    synchronized boolean isClosed(long number) {
        return number != 0 && number == closed;
    }

    /** The engine says that a sheet is over; whether it was the open one, which is then closed. */
    synchronized boolean end(long number) {
        if (number == 0 || number != sheet) return false;
        go(What.NOTHING);
        return true;
    }

    /** The person pressed "allow", "deny" or "close" on sheet number; whether it is open, and the press to be said. */
    synchronized boolean press(long number, String press) {
        if (number == 0 || number != sheet) return false;
        allowed = 0;
        if (press.equals("allow")) {
            if (question) allowed = number;
        } else if (!question || press.equals("close")) {
            // A question that was denied stays open until the engine says how it went.
            closed = number;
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

    /** The app locked itself: whoever opens it again presses anew. */
    synchronized void lock() {
        allowed = 0;
    }

    /** Back, one step: -1 when that is the page's own; else the number of the sheet it closed, or 0. */
    synchronized long back() {
        long was = sheet;
        if (was != 0) closed = was;
        switch (what) {
            case NOTHING:
                return -1;
            case CAMERA:
                // Without go(): the settings may still be under the form.
                what = What.FORM;
                break;
            case LICENCES:
                what = What.ABOUT;
                break;
            case PASTE:
            case CERT:
                // What is typed there, and where the settings are, stays too.
                what = wants;
                break;
            case FORM:
            case ARENA:
            case CONNECTION:
            case ABOUT:
                go(under);
                break;
            default:
                go(What.NOTHING);
        }
        return was;
    }

    // ---- pairing ----

    /** A code goes to the engine: what it says of a pairing from now on is shown. */
    synchronized void code() {
        passes = false;
    }

    /** How a pairing stands, or how it ended (over): whether it is drawn. */
    synchronized boolean pairing(boolean over) {
        if (passes) return false;
        go(What.DIGITS);
        pairs = !over;
        return true;
    }

    /** The digits are about to be left: whether a pairing goes on that the engine must end. */
    synchronized boolean leavesPairing() {
        if (!pairs) return false;
        pairs = false;
        passes = true;
        return true;
    }

    /** The engine's parts began anew: they know no sheet, no pairing and no certificate of before. */
    synchronized void anew() {
        leavesPairing();
        if (what == What.SHEET || what == What.DIGITS) go(What.NOTHING);
        if (what == What.CERT) what = wants;
    }
}
