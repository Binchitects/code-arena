package codearena.shell;

import java.math.BigDecimal;
import java.nio.charset.StandardCharsets;
import java.util.Base64;
import java.util.Locale;

/**
 * One line of the shell's for the engine (docs/phone-protocol.md, "From shell to engine"), as JSON in UTF-8. Written by
 * hand: Android's own JSON classes are not there in a unit test, and the lines are flat.
 */
final class Line {
    /** The most the engine takes of a code, of a link and of the phone's name, in bytes. */
    private static final int CODE = 1024;

    private static final int LINK = 512;
    private static final int NAME = 64;

    /** Of Arena's address, of a user's name, of the IP address, and of words shared into the app. */
    private static final int SHORT = 512;

    private static final int NUMBER = 64;
    private static final int WORDS = 64 * 1024;

    /** Where Android keeps the system's certificates: the first from Android 14 on, the second before it. */
    private static final String[] CERTS = {"/apex/com.android.conscrypt/cacerts", "/system/etc/security/cacerts"};

    private final StringBuilder text = new StringBuilder("{");

    private Line() {}

    static Line of(String type) {
        return new Line().put("type", type);
    }

    Line put(String name, String value) {
        name(name);
        quote(value);
        return this;
    }

    Line put(String name, boolean value) {
        name(name).append(value);
        return this;
    }

    Line put(String name, long value) {
        name(name).append(value);
        return this;
    }

    Line put(String name, BigDecimal value) {
        name(name).append(value.toPlainString());
        return this;
    }

    /** Only when there is something to say. */
    private Line some(String name, String value) {
        return value.isEmpty() ? this : put(name, value);
    }

    byte[] bytes() {
        return (text + "}").getBytes(StandardCharsets.UTF_8);
    }

    private StringBuilder name(String name) {
        if (text.length() > 1) text.append(',');
        quote(name);
        return text.append(':');
    }

    private void quote(String value) {
        text.append('"');
        for (int i = 0; i < value.length(); i++) {
            char c = value.charAt(i);
            if (c == '"' || c == '\\') {
                text.append('\\').append(c);
            } else if (c < ' ') {
                text.append(String.format(Locale.ROOT, "\\u%04x", (int) c));
            } else {
                text.append(c);
            }
        }
        text.append('"');
    }

    /** What Engine.start is given. */
    static byte[] setup(String folder, String name, String app, String android) {
        Line line = new Line().put("folder", folder);
        line.name("certs").append('[');
        for (int i = 0; i < CERTS.length; i++) {
            if (i > 0) line.text.append(',');
            line.quote(CERTS[i]);
        }
        line.text.append(']');
        return line.put("name", cut(name)).put("app", app).put("android", android).bytes();
    }

    /** The phone's two public keys (SPKI); yes: null on a phone with no screen lock. */
    static byte[] keys(byte[] who, byte[] yes) {
        Line line = of("shell_keys").put("who", Base64.getEncoder().encodeToString(who));
        if (yes != null) line.put("yes", Base64.getEncoder().encodeToString(yes));
        return line.bytes();
    }

    /** A code read or pasted; null for what is none by its length. What it says is the engine's to judge. */
    static byte[] code(String text) {
        String code = text.trim();
        if (code.isEmpty() || size(code) > CODE) return null;
        return of("shell_code").put("text", code).bytes();
    }

    /** A link that opened the app; null for one that is not ours. */
    static byte[] link(String url) {
        if (url == null || !url.startsWith("codearena://") || size(url) > LINK) return null;
        return of("shell_link").put("url", url).bytes();
    }

    /**
     * Signing in with a password, which goes beside the line; null when a field is longer than the engine takes. address
     * and cert, the way there: null for one that is as it was.
     */
    static byte[] signin(String url, String address, String cert, String user, BigDecimal budget) {
        if (isLong(url, address) || size(user) > SHORT) return null;
        return of("shell_signin").put("url", url).way(address, cert).put("user", user).put("budget", budget).bytes();
    }

    /** Signing in with a key, which goes beside the line; null as with signin. */
    static byte[] key(String url, String address, String cert) {
        if (isLong(url, address)) return null;
        return of("shell_key").put("url", url).way(address, cert).bytes();
    }

    /** Another way to the Arena that is signed in to; anyway: without trying it. */
    static byte[] connection(String address, String cert, boolean anyway) {
        Line line = of("shell_connection").way(address, cert == null ? "keep" : cert);
        return anyway ? line.put("anyway", true).bytes() : line.bytes();
    }

    /** Arena's address as it stands there, asked for its names; null for one that is too long to be one. */
    static byte[] place(String url) {
        return isLong(url, null) ? null : of("shell_place").put("url", url).bytes();
    }

    /** A certificate, whose bytes go beside the line, for the Arena with that address. */
    static byte[] cert(String url) {
        return isLong(url, null) ? of("shell_cert").bytes() : of("shell_cert").some("url", url).bytes();
    }

    static byte[] certUse(String sha256, boolean yes) {
        return of("shell_cert_use").put("sha256", sha256).put("use", yes ? "yes" : "no").bytes();
    }

    private static boolean isLong(String url, String address) {
        return size(url) > SHORT || (address != null && size(address) > NUMBER);
    }

    private Line way(String address, String cert) {
        if (address != null) put("address", address);
        if (cert != null) put("cert", cert);
        return this;
    }

    /** What the person typed as dollars a month, in whichever digits; null: that is no such number. */
    static BigDecimal dollars(String typed) {
        String number = typed.trim().replace(',', '.').replace('\u066b', '.');
        if (number.isEmpty() || number.length() > 9) return null;
        for (int i = 0; i < number.length(); i++) {
            if (number.charAt(i) != '.' && !Character.isDigit(number.charAt(i))) return null;
        }
        try {
            BigDecimal dollars = new BigDecimal(number);
            return dollars.signum() > 0 ? dollars : null;
        } catch (NumberFormatException e) {
            return null;
        }
    }

    /** Words another app shared; null for none, or for more than a message holds. */
    static byte[] shared(String text) {
        if (text.trim().isEmpty() || size(text) > WORDS) return null;
        return of("shell_shared").put("text", text).bytes();
    }

    /** Taken off this phone: "computer" with its id, "arena", "everything". */
    static byte[] forget(String what, String id) {
        return of("shell_forget").put("what", what).some("id", id).bytes();
    }

    private static int size(String text) {
        return text.getBytes(StandardCharsets.UTF_8).length;
    }

    /** As much of a name as the computer takes, not cut within a sign. */
    private static String cut(String name) {
        int end = 0;
        int bytes = 0;
        while (end < name.length()) {
            int sign = name.codePointAt(end);
            int next = end + Character.charCount(sign);
            bytes += size(name.substring(end, next));
            if (bytes > NAME) break;
            end = next;
        }
        return name.substring(0, end);
    }
}
