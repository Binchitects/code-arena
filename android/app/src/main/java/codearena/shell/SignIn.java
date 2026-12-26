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
    String address = "";
    String user = "";
    String budget = DOLLARS;

    /** A key made in Arena is pasted, in the place of name and password. */
    boolean pasted;

    /** The engine's sentence to it; none: empty. */
    String text = "";

    /** The certificate that is looked at. */
    String sha256 = "";

    String name = "";

    /** What was typed is with the engine, which has not said yet how it ended. */
    private boolean going;

    /** The screen is opened: what goes on stands as it is, what is over begins anew. */
    void opens() {
        if (!going) to(Step.FORM, "");
    }

    /** The person pressed "Sign in". */
    void begins() {
        going = true;
        to(Step.WORKING, "");
    }

    /** What went on is over and nobody will say so: signed out, or the engine's parts began anew. */
    void ends() {
        going = false;
        to(Step.FORM, "");
    }

    /** What was typed cannot go to the engine. */
    void refuses(String why) {
        to(Step.FORM, why);
    }

    /** The engine's show_signin. Whether another picture is to be drawn; if not, only empty fields may have been filled. */
    boolean heard(String state, String url, String address, String text) {
        Step before = step;
        String said = this.text;
        switch (state) {
            case "ready":
                // The computer's words for the form come when they come: what the person typed meanwhile stays, and so
                // does what goes on.
                if (this.url.isEmpty()) this.url = url;
                if (this.address.isEmpty() && this.url.equals(url)) this.address = address;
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
                to(Step.DONE, text);
                break;
            case "failed":
                going = false;
                to(Step.FORM, text);
                break;
            default:
                return false;
        }
        return step != before || !this.text.equals(said);
    }

    /** The engine's show_ca. */
    void looks(String sha256, String name, String text) {
        this.sha256 = sha256;
        this.name = name;
        to(Step.CA, text);
    }

    private void to(Step step, String text) {
        this.step = step;
        this.text = text;
    }
}
