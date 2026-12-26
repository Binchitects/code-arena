package codearena.shell;

import static org.junit.Assert.assertArrayEquals;
import static org.junit.Assert.assertEquals;

import java.nio.charset.StandardCharsets;
import org.junit.Test;

public class SecretTest {
    private static byte[] bytes(String text) {
        return text.getBytes(StandardCharsets.UTF_8);
    }

    @Test
    public void everySignOfAPasswordArrives() {
        String typed = " گذر 😀 word ";
        assertArrayEquals(bytes(typed), Secret.of(typed, false));
        assertEquals(0, Secret.of("", false).length);
    }

    @Test
    public void aPastedKeyLosesTheBlanksAroundIt() {
        assertArrayEquals(bytes("sk-1 2"), Secret.of("\n sk-1 2 \n", true));
        assertEquals(0, Secret.of(" \n", true).length);
    }
}
