package codearena.shell;

/**
 * The way to an Arena as it stands under "Connection": its IP address and its certificate, what the engine said of
 * them and what the person changed. One is the sign-in's, one the settings'. No Android in it.
 */
final class Way {
    /** What is said to the engine of the certificate besides the number of one. */
    static final String NONE = "none";

    static final String THEIRS = "theirs";

    /** What stands in the field, and what stood there before the person changed it. */
    String address = "";

    private String was = "";

    private boolean typed;

    /** The certificate that is to count, or null. */
    Cert cert;

    /** What the person said of the certificate: a number, one of the two words above, or nothing: empty. */
    private String choice = "";

    /** The computer that brought what is there of both, by its name; none: empty. */
    private String from = "";

    /** The computer whose certificate is not used, by its name; none: empty. */
    String offer = "";

    /** Arena's two names, as the engine makes them of the address above; none: empty. */
    String name = "";

    String gateway = "";

    /** Which address these names are of, and whether it is asked for. */
    private String of = "";

    /** Why the address above is none, and the IP address that stands in it; none: empty. */
    String why = "";

    String number = "";

    /** What is said against the certificate that was chosen: it is not for one of the names; none: empty. */
    String warns = "";

    /** Why the last file or text was not taken; none: empty. */
    String refused = "";

    /** What is under "Connection" is in sight. */
    boolean open;

    // ---- what the engine knows ----

    /** What there is, or what a computer knows: where the person has changed something, that stays. */
    void knows(String address, Cert cert, String from, String offer) {
        was = address;
        if (typed) {
            typed = !this.address.equals(address);
        } else {
            this.address = address;
        }
        if (choice.isEmpty()) this.cert = cert;
        this.from = from;
        this.offer = offer;
    }

    /** The address above as it stands now; whether the engine is to be asked for its names. */
    boolean asks(String url) {
        if (url.equals(of)) return false;
        of = url;
        says("", "", "", "", "");
        return !url.isEmpty();
    }

    /** The engine's show_place: whether it is of the address that stands there now. */
    boolean names(String url, String name, String gateway, String warns, String why, String number) {
        if (!url.equals(of)) return false;
        says(name, gateway, warns, why, number);
        return true;
    }

    private void says(String name, String gateway, String warns, String why, String number) {
        this.name = name;
        this.gateway = gateway;
        this.warns = warns;
        this.why = why;
        this.number = number;
    }

    // ---- what the person says ----

    void types(String address) {
        if (address.equals(this.address)) return;
        this.address = address;
        typed = !address.equals(was);
    }

    /** They looked at it and said yes. */
    void uses(Cert cert) {
        this.cert = cert;
        choice = cert.sha256;
        refused = "";
    }

    void takesAway() {
        // The computer's own can be had back.
        if (choice.isEmpty() && !from.isEmpty()) offer = from;
        cert = null;
        choice = NONE;
        warns = "";
        refused = "";
    }

    void usesTheirs() {
        cert = null;
        choice = THEIRS;
        warns = "";
        refused = "";
    }

    /** Whether the person changed something here that does not count yet. */
    boolean isChanged() {
        return typed || !choice.isEmpty();
    }

    /** The names are asked for once more: another certificate is held against them. */
    void again() {
        of = "";
    }

    /** The screen was left: whether something was chosen there, which the engine is to forget too. */
    boolean leaves() {
        boolean chosen = !choice.isEmpty();
        if (chosen) cert = null;
        choice = "";
        warns = "";
        refused = "";
        open = false;
        return chosen;
    }

    /** What was changed counts now. */
    void counts() {
        was = address;
        typed = false;
        choice = "";
        refused = "";
    }

    boolean isTheirs() {
        return choice.equals(THEIRS);
    }

    /** The computer that brought the certificate that is there, and the person said nothing of it; none: empty. */
    String brought() {
        return cert != null && choice.isEmpty() ? cert.from : "";
    }

    /** The computer that brought all of it that is there; none: empty. */
    String from() {
        return typed || !choice.isEmpty() || line().isEmpty() ? "" : from;
    }

    /** What is there, in one line; nothing: empty. */
    String line() {
        String named = cert == null ? isTheirs() ? offer : "" : cert.name;
        if (address.isEmpty() || named.isEmpty()) return address + named;
        return address + " \u00b7 " + named;
    }

    // ---- what is said to the engine ----

    /** Null: as it was. Empty: the person emptied it. */
    String saidAddress() {
        return typed ? number(address) : null;
    }

    /** Null: as it was. */
    String saidCert() {
        return choice.isEmpty() ? null : choice;
    }

    /** Whether what stands in the field is an IP address, or nothing. */
    boolean isRight() {
        return number(address) != null;
    }

    // ---- an IP address ----

    /** One as the engine reads it, of what was typed in whichever digits; empty for nothing, null for none. */
    static String number(String typed) {
        StringBuilder all = new StringBuilder();
        for (char c : typed.trim().toCharArray()) {
            all.append(Character.isDigit(c) ? (char) ('0' + Character.digit(c, 10)) : c);
        }
        String text = all.toString();
        if (text.startsWith("[") && text.endsWith("]")) text = text.substring(1, text.length() - 1);
        return text.isEmpty() || isFour(text) || isSix(text) ? text : null;
    }

    private static boolean isFour(String text) {
        String[] parts = text.split("\\.", -1);
        if (parts.length != 4) return false;
        for (String each : parts) {
            if (!each.matches("0|[1-9][0-9]{0,2}") || Integer.parseInt(each) > 255) return false;
        }
        return true;
    }

    /** Eight parts of up to four signs, of which one row of noughts may be left out; the last two may be an IPv4. */
    private static boolean isSix(String text) {
        int left = text.indexOf("::");
        if (left != text.lastIndexOf("::")) return false;
        if (left < 0) return parts(text, true) == 8;
        int before = parts(text.substring(0, left), false);
        int after = parts(text.substring(left + 2), true);
        return before >= 0 && after >= 0 && before + after < 8;
    }

    /** How many parts there are; -1: something is none. */
    private static int parts(String text, boolean last) {
        if (text.isEmpty()) return 0;
        String[] parts = text.split(":", -1);
        int all = parts.length;
        for (int i = 0; i < parts.length; i++) {
            if (last && i == parts.length - 1 && isFour(parts[i])) {
                all++;
            } else if (!parts[i].matches("[0-9a-fA-F]{1,4}")) {
                return -1;
            }
        }
        return all;
    }

    /**
     * Arena's address without the number that stands where its name belongs: what comes before the name, and what comes
     * after it.
     */
    static String[] nameless(String url) {
        String whole = url.trim();
        int scheme = whole.indexOf("://");
        String before = scheme < 0 ? "https://" : whole.substring(0, scheme + 3);
        String rest = scheme < 0 ? whole : whole.substring(scheme + 3);
        int end = 0;
        boolean many = rest.indexOf(':') != rest.lastIndexOf(':');
        if (rest.startsWith("[")) {
            end = rest.indexOf(']') + 1;
        } else {
            while (end < rest.length() && rest.charAt(end) != '/' && (many || rest.charAt(end) != ':')) end++;
        }
        return new String[] {before, rest.substring(end)};
    }
}
