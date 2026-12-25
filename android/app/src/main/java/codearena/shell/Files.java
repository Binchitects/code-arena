package codearena.shell;

/** The page's own address and its files. No Android in it: a unit test runs it. */
final class Files {
    /** A name no DNS knows (.invalid is kept free for that): the web view is given every file by the app itself. */
    static final String ORIGIN = "https://code-arena.invalid";

    static final String START = ORIGIN + "/phone.html";

    /**
     * Sent with every file, beside the policy the page carries itself: whatever a chat's text might make of the page,
     * it has no connection, no frame, no worker and no form.
     */
    static final String POLICY =
            "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; font-src 'self';"
                    + " img-src 'self' data:; worker-src 'none'; base-uri 'none'; form-action 'none';"
                    + " frame-ancestors 'none'";

    /** The first Chrome that knows color-mix(), which the page's colours are made with. */
    private static final int CHROME = 111;

    private Files() {}

    /** Whether an address is the page's own, wherever in it the person is. */
    static boolean isPage(String url) {
        return url != null && (url.equals(START) || url.startsWith(START + "#"));
    }

    /** Whether the phone's web view (its version, as 110.0.5481.65) is older than the page needs. */
    static boolean tooOld(String version) {
        if (version == null) return false;
        try {
            return Integer.parseInt(version.split("\\.", 2)[0]) < CHROME;
        } catch (NumberFormatException e) {
            return false;
        }
    }

    /** The asset an address stands for; null for every address that is not the page's. */
    static String asset(String url) {
        if (isPage(url)) url = START;
        if (!url.startsWith(ORIGIN + "/")) return null;
        String path = url.substring(ORIGIN.length() + 1);
        for (int i = 0; i < path.length(); i++) {
            char c = path.charAt(i);
            boolean plain = (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || (c >= '0' && c <= '9');
            if (!plain && "/._-".indexOf(c) < 0) return null;
        }
        if (path.isEmpty() || path.startsWith("/") || path.contains("..")) return null;
        return "page/" + path;
    }

    /** What a file is, by its name. A script is run by a web view only when it is told that it is one. */
    static String type(String path) {
        String end = path.substring(path.lastIndexOf('.') + 1);
        switch (end) {
            case "html":
                return "text/html";
            case "js":
                return "text/javascript";
            case "css":
                return "text/css";
            case "svg":
                return "image/svg+xml";
            case "ttf":
                return "font/ttf";
            case "woff2":
                return "font/woff2";
            default:
                return "application/octet-stream";
        }
    }
}
