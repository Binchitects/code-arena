package codearena.shell;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertSame;
import static org.junit.Assert.assertTrue;

import org.junit.Test;

public class SignsTest {
    /** A command that looks otherwise than it is: what makes it so is named. */
    @Test
    public void whatHidesInATextIsSeen() {
        assertEquals("rm \u27e8U+202E\u27e9txt.exe", Signs.seen("rm \u202etxt.exe"));
        assertEquals("ls\u27e8U+000D\u27e9rm", Signs.seen("ls\rrm"));
        assertEquals("a\u27e8U+200B\u27e9b\u27e8U+001B\u27e9[2K", Signs.seen("a\u200bb\u001b[2K"));
        assertEquals("a\u27e8U+E0041\u27e9 😀", Signs.seen("a" + new String(Character.toChars(0xe0041)) + " 😀"));
    }

    @Test
    public void aPlainTextStaysAsItIs() {
        String[] plain = {"", "npm test -- --grep \"basket\"\n\tx", "می\u200cشود 😀", "a\r\nb"};
        for (String each : plain) assertSame(each, Signs.seen(each));
    }

    @Test
    public void aNumberIsWrittenAsOpensslWritesIt() {
        assertEquals("9F:0A:FF", Signs.number("9f0aff"));
        assertEquals("", Signs.number(""));
        assertEquals("9F:0", Signs.number("9f0"));
    }

    @Test
    public void theEndIsSeenWhenItWasInSight() {
        assertTrue("all of it fits", Signs.atEnd(0, 500, 400, 0));
        assertFalse(Signs.atEnd(0, 500, 1200, 8));
        assertFalse(Signs.atEnd(600, 500, 1200, 8));
        assertTrue(Signs.atEnd(692, 500, 1200, 8));
        assertFalse("not laid out yet", Signs.atEnd(0, 0, 0, 8));
    }
}
