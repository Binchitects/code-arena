package codearena.shell;

/**
 * Where signing in to Arena stands, and what was typed for it that is no secret: a screen may be drawn anew at any time.
 * A password, a code and a key are never here. No Android in it.
 */
final class SignIn {
    enum Step {
        FORM,
        WORKING,
        /** The second factor's code is asked for. */
        CODE,
        /** The person looks at a certificate nobody here knows. */
        CA,
        DONE
    }

    /** What a key may cost a month, unless the person says another number. */
    private static final String DOLLARS = "10";

    Step step = Step.FORM;
    String url = "";
    String user = "";
    String budget = DOLLARS;

    /** A key made in Arena is pasted, in the place of name and password. */
    boolean pasted;

    /** The engine's sentence to it; none: empty. Whether it says what went wrong. */
    String text = "";

    boolean failed;

    /** The app was locked over a password or a key that was typed: it is gone, and the form says why it is empty. */
    boolean emptied;

    /** What stands under "Connection". */
    final Way way = new Way();

    /** The certificate nobody here knows, which is looked at: its number, its own name, whether it is a CA. */
    String sha256 = "";

    String name = "";
    boolean ca = true;

    /** The Arena the engine knows a way to, and that way. */
    private String known = "";

    private Runnable knows = () -> {};

    /** What was typed is with the engine, which has not said yet how it ended. */
    private boolean going;

    /** The screen of one that went on was left: what is still on its way of it is passed over until the next begins. */
    private boolean left;

    /** The screen is opened: what goes on stands as it is, what is over begins anew. */
    void opens() {
        emptied = false;
        if (!going) to(Step.FORM, "");
    }

    /** The person pressed "Sign in". */
    void begins() {
        going = true;
        left = false;
        emptied = false;
        to(Step.WORKING, "");
    }

    /** What went on is over and nobody will say so: signed out, or the engine's parts began anew. */
    void ends() {
        going = false;
        left = false;
        to(Step.FORM, "");
    }

    /** The screen is left: whether a sign-in went on, which the engine is to give up. */
    boolean leaves() {
        if (!going) return false;
        going = false;
        left = true;
        to(Step.FORM, "");
        return true;
    }

    /** Whether what the engine says is of a sign-in that was given up. One that went through before stays. */
    boolean passes(String state) {
        return left && !state.equals("done") && !state.equals("ready");
    }

    /** What was typed cannot go to the engine. */
    void refuses(String why) {
        emptied = false;
        to(Step.FORM, why);
        failed = true;
    }

    /** What the engine knows of the Arena with that address, for the form's empty places. */
    void knows(String url, String address, Cert cert, String from, String offer) {
        known = url;
        knows = () -> way.knows(address, cert, from, offer);
        // The words come when they come: what the person typed meanwhile stays.
        types(this.url.isEmpty() ? url : this.url);
    }

    /** Arena's address as it stands there now. The way to another Arena than that one is not this one's. */
    void types(String url) {
        this.url = url;
        if (!url.isEmpty() && url.equals(known)) {
            knows.run();
        } else {
            way.knows("", null, "", "");
        }
    }

    /** The engine's show_signin. Whether another picture is to be drawn. */
    boolean heard(String state, String text) {
        Step before = step;
        String said = this.text;
        switch (state) {
            case "ready":
                // The words for the form change nothing in what goes on.
                if (!going) to(Step.FORM, text);
                break;
            case "working":
                to(Step.WORKING, "");
                break;
            case "code":
                to(Step.CODE, text);
                break;
            case "done":
                going = false;
                left = false;
                way.counts();
                to(Step.DONE, text);
                break;
            case "failed":
                going = false;
                to(Step.FORM, text);
                failed = true;
                break;
            default:
                return false;
        }
        return step != before || !this.text.equals(said);
    }

    /** The engine's show_ca. */
    void looks(String sha256, String name, boolean ca, String text) {
        this.ca = ca;
        this.sha256 = sha256;
        this.name = name;
        to(Step.CA, text);
    }

    private void to(Step step, String text) {
        this.step = step;
        this.text = text;
        failed = false;
    }
}
