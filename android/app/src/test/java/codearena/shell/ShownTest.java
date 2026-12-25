package codearena.shell;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

import org.junit.Test;

public class ShownTest {
    private final Shown shown = new Shown();

    @Test
    public void aYesIsSignedOnceForTheSheetThePersonPressedAllowOn() {
        shown.sheet(4, true);
        assertFalse("nobody pressed", shown.take(4));
        assertTrue(shown.press(4, "allow"));
        assertFalse("another sheet", shown.take(5));
        assertTrue(shown.take(4));
        assertFalse("a second signature for one press", shown.take(4));
        assertTrue(shown.press(4, "allow"));
        assertTrue("pressed again", shown.take(4));
    }

    @Test
    public void withNoSheetThereIsNoYes() {
        assertFalse(shown.take(0));
        assertFalse(shown.press(0, "allow"));
        assertFalse(shown.take(0));
        shown.sheet(0, true);
        assertFalse(shown.press(0, "allow"));
        assertFalse(shown.take(0));
    }

    @Test
    public void aPressCountsForTheOpenSheetAlone() {
        shown.sheet(4, true);
        shown.sheet(5, true);
        assertFalse("replaced meanwhile", shown.press(4, "allow"));
        assertFalse(shown.take(4));
        assertFalse(shown.take(5));
        assertTrue(shown.press(5, "allow"));
        assertTrue(shown.end(5));
        assertFalse("answered on the computer meanwhile", shown.take(5));
        assertFalse(shown.press(5, "allow"));
    }

    @Test
    public void whatComesAfterTheAllowTakesItBack() {
        String[] others = {"deny", "close"};
        for (String press : others) {
            shown.sheet(4, true);
            assertTrue(shown.press(4, "allow"));
            assertTrue(shown.press(4, press));
            assertFalse(press, shown.take(4));
        }
        shown.sheet(6, true);
        assertTrue(shown.press(6, "allow"));
        shown.sheet(7, true);
        assertFalse("a new sheet", shown.take(6));
        assertTrue(shown.press(7, "allow"));
        shown.go(Shown.What.FORM);
        assertFalse("another screen", shown.take(7));
        shown.sheet(8, true);
        assertTrue(shown.press(8, "allow"));
        assertEquals(8, shown.back());
        assertFalse("back", shown.take(8));
    }

    /** Pairing is signed by the key "who": its Allow is not a yes to anything else. */
    @Test
    public void theAllowOfPairingSignsNoYes() {
        shown.sheet(5, false);
        assertTrue(shown.press(5, "allow"));
        assertFalse(shown.take(5));
    }

    @Test
    public void aSheetIsClosedByItsOwnEndAlone() {
        shown.sheet(5, true);
        assertFalse(shown.end(4));
        assertEquals(Shown.What.SHEET, shown.what());
        assertTrue(shown.end(5));
        assertEquals(Shown.What.NOTHING, shown.what());
        shown.sheet(6, false);
        shown.go(Shown.What.DIGITS);
        assertFalse("the digits took its place", shown.end(6));
        assertEquals(Shown.What.DIGITS, shown.what());
    }

    /** A refused question stays until the engine says how it went. */
    @Test
    public void aDeniedQuestionStaysAndADeniedPairingGoes() {
        shown.sheet(5, true);
        assertTrue(shown.press(5, "deny"));
        assertEquals(Shown.What.SHEET, shown.what());
        assertTrue(shown.press(5, "close"));
        assertEquals(Shown.What.NOTHING, shown.what());
        shown.sheet(6, false);
        assertTrue(shown.press(6, "deny"));
        assertEquals(Shown.What.NOTHING, shown.what());
    }

    @Test
    public void backGoesOneStep() {
        assertEquals("the page's own", -1, shown.back());
        shown.go(Shown.What.CAMERA);
        assertEquals(0, shown.back());
        assertEquals(Shown.What.FORM, shown.what());
        assertEquals(0, shown.back());
        assertEquals(Shown.What.NOTHING, shown.what());
        shown.go(Shown.What.DIGITS);
        assertEquals(0, shown.back());
        assertEquals(Shown.What.NOTHING, shown.what());
        shown.sheet(9, false);
        assertEquals("the sheet that is closed by it", 9, shown.back());
        assertEquals(Shown.What.NOTHING, shown.what());
    }
}
