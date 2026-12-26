package codearena.shell;

import java.nio.ByteBuffer;
import java.nio.CharBuffer;
import java.nio.charset.StandardCharsets;
import java.util.Arrays;

/** A password, a code or a key on its way from its field to the engine: bytes, never a String, which nobody can wipe. */
final class Secret {
    private Secret() {}

    /** What was typed, without the blanks around it when it is a key or a code. Who gets it overwrites it. */
    static byte[] of(CharSequence typed, boolean trim) {
        int from = 0;
        int to = typed.length();
        while (trim && from < to && Character.isWhitespace(typed.charAt(from))) from++;
        while (trim && to > from && Character.isWhitespace(typed.charAt(to - 1))) to--;
        char[] signs = new char[to - from];
        for (int i = 0; i < signs.length; i++) signs[i] = typed.charAt(from + i);
        ByteBuffer made = StandardCharsets.UTF_8.encode(CharBuffer.wrap(signs));
        byte[] bytes = new byte[made.remaining()];
        made.get(bytes);
        Arrays.fill(signs, '\0');
        if (made.hasArray()) Arrays.fill(made.array(), (byte) 0);
        return bytes;
    }
}
