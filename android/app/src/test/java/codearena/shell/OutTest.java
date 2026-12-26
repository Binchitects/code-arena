package codearena.shell;

import static org.junit.Assert.assertArrayEquals;
import static org.junit.Assert.assertEquals;

import java.nio.charset.StandardCharsets;
import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import org.junit.Test;

public class OutTest {
    private final ArrayDeque<Runnable> later = new ArrayDeque<>();
    private final List<String> heard = new ArrayList<>();
    private final Out out =
            new Out(
                    later::add,
                    (line, secret) -> {
                        String beside = secret == null ? "" : " " + new String(secret, StandardCharsets.UTF_8);
                        heard.add(new String(line, StandardCharsets.UTF_8) + beside);
                        if (beside.contains("throws")) throw new IllegalStateException("on purpose");
                    });

    private void run() {
        while (!later.isEmpty()) later.remove().run();
    }

    private static byte[] bytes(String text) {
        return text.getBytes(StandardCharsets.UTF_8);
    }

    @Test
    public void theKeysAreTheFirstLineWhateverIsSaidWhileTheyAreMade() {
        out.begin(
                () -> {
                    out.say(bytes("front"), null);
                    return bytes("keys");
                });
        out.say(bytes("code"), null);
        assertEquals("nothing is waited for by who says it", 0, heard.size());
        run();
        assertEquals(Arrays.asList("keys", "code", "front"), heard);
        // After a new start of the engine's they come again, before what follows.
        out.begin(() -> bytes("keys"));
        out.say(bytes("more"), null);
        run();
        assertEquals(Arrays.asList("keys", "code", "front", "keys", "more"), heard);
    }

    @Test
    public void withoutKeysTheRestStillGoes() {
        out.begin(() -> null);
        out.say(bytes("front"), null);
        run();
        assertEquals(Arrays.asList("front"), heard);
    }

    @Test
    public void aSecretIsOverwrittenOnceItWasSaid() {
        byte[] secret = bytes("word");
        out.say(bytes("signin"), secret);
        run();
        assertEquals(Arrays.asList("signin word"), heard);
        assertArrayEquals(new byte[4], secret);
        byte[] other = bytes("throws");
        out.say(bytes("signin"), other);
        try {
            run();
        } catch (IllegalStateException e) {
            // What is looked at comes after it.
        }
        assertArrayEquals(new byte[6], other);
    }
}
