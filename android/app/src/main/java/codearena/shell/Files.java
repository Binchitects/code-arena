package codearena.shell;

/** The page's own address and its files. No Android in it: a unit test runs it. */
final class Files {
    /** A name no DNS knows (.invalid is kept free for that): the web view is given every file by the app itself. */
    static final String ORIGIN = "https://code-arena.invalid";

    static final String START = ORIGIN + "/phone.html";

    private Files() {}

    /** The asset an address stands for; null for every address that is not the page's. */
    static String asset(String url) {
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
