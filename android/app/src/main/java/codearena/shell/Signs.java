package codearena.shell;

import java.util.Locale;

/** How what a person says yes to is written, so that they see what is there. No Android in it. */
final class Signs {
    private Signs() {}

    /**
     * A text with each sign named that is not seen itself and could make the rest look like something else: one that
     * turns the direction, moves the line back, or takes no room. Line ends and tabs stay, and the joiners that Persian
     * is written with.
     */
    static String seen(String text) {
        StringBuilder all = null;
        int next;
        for (int i = 0; i < text.length(); i = next) {
            int sign = text.codePointAt(i);
            next = i + Character.charCount(sign);
            // The line end of Windows is one.
            boolean end = sign == '\r' && next < text.length() && text.charAt(next) == '\n';
            boolean hidden = isHidden(sign) && !end;
            if (hidden && all == null) all = new StringBuilder(text.substring(0, i));
            if (hidden) {
                all.append(String.format(Locale.ROOT, "\u27e8U+%04X\u27e9", sign));
            } else if (all != null) {
                all.appendCodePoint(sign);
            }
        }
        return all == null ? text : all.toString();
    }

    private static boolean isHidden(int sign) {
        if (sign == '\n' || sign == '\t') return false;
        return Character.isISOControl(sign)
                || sign == 0xad
                || sign == 0x61c
                || sign == 0x200b
                || sign == 0x200e
                || sign == 0x200f
                || (sign >= 0x2028 && sign <= 0x202e)
                || (sign >= 0x2060 && sign <= 0x206f)
                || sign == 0x3164
                || sign == 0xfeff
                || (sign >= 0xe0000 && sign <= 0xe007f);
    }

    /** The number of a certificate as openssl writes it: 9F:9F:9F. */
    static String number(String hex) {
        StringBuilder all = new StringBuilder();
        String large = hex.toUpperCase(Locale.ROOT);
        for (int i = 0; i < large.length(); i += 2) {
            if (i > 0) all.append(':');
            all.append(large, i, Math.min(i + 2, large.length()));
        }
        return all.toString();
    }

    /** Whether the end of what is that high was in sight in a room of that height, scrolled to at. */
    static boolean atEnd(int at, int room, int high, int slack) {
        return high > 0 && room > 0 && at + room + slack >= high;
    }
}
