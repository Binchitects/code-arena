package codearena.shell;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

import org.junit.Test;

public class ShownTest {
    private final Shown shown = new Shown();

    private void question(long number) {
        shown.sheet(number, true, "rm -r build", false);
    }

    private void pairing(long number) {
        shown.sheet(number, false, "Pair with SHOP-PC?", false);
    }

    @Test
    public void aYesIsSignedOnceForTheSheetThePersonPressedAllowOn() {
        question(4);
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
        question(0);
        assertFalse(shown.press(0, "allow"));
        assertFalse(shown.take(0));
    }

    @Test
    public void aPressCountsForTheOpenSheetAlone() {
        question(4);
        question(5);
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
            question(4);
            assertTrue(shown.press(4, "allow"));
            assertTrue(shown.press(4, press));
            assertFalse(press, shown.take(4));
        }
        question(6);
        assertTrue(shown.press(6, "allow"));
        question(7);
        assertFalse("a new sheet", shown.take(6));
        assertTrue(shown.press(7, "allow"));
        shown.go(Shown.What.FORM);
        assertFalse("another screen", shown.take(7));
        question(8);
        assertTrue(shown.press(8, "allow"));
        assertEquals(8, shown.back());
        assertFalse("back", shown.take(8));
    }

    /** The engine draws the open sheet again to say how far the answer is: that is no other question. */
    @Test
    public void theSameSheetWithAnotherStateKeepsThePress() {
        question(4);
        assertTrue(shown.press(4, "allow"));
        question(4);
        assertTrue("signing", shown.take(4));
        question(4);
        assertFalse("one press, one signature", shown.take(4));
        assertEquals(4, shown.open());
    }

    @Test
    public void whatIsAnotherQuestionTakesThePressBack() {
        question(4);
        assertTrue(shown.press(4, "allow"));
        question(5);
        assertFalse("another number", shown.take(4));
        assertFalse(shown.take(5));
        assertTrue(shown.press(5, "allow"));
        shown.sheet(5, true, "rm -r /", false);
        assertFalse("other words under the same number", shown.take(5));
        assertTrue(shown.press(5, "allow"));
        shown.sheet(5, true, "rm -r /", true);
        assertFalse("settled elsewhere meanwhile", shown.take(5));
        assertTrue(shown.press(5, "allow"));
        shown.sheet(5, false, "rm -r /", false);
        assertFalse("pairing's sheet", shown.take(5));
        question(6);
        assertTrue(shown.press(6, "allow"));
        shown.lock();
        assertFalse("the app was locked meanwhile", shown.take(6));
        assertEquals("its sheet is still there", 6, shown.open());
    }

    /** Pairing is signed by the key "who": its Allow is not a yes to anything else. */
    @Test
    public void theAllowOfPairingSignsNoYes() {
        pairing(5);
        assertTrue(shown.press(5, "allow"));
        assertFalse(shown.take(5));
    }

    @Test
    public void aSheetIsClosedByItsOwnEndAlone() {
        question(5);
        assertFalse(shown.end(4));
        assertEquals(Shown.What.SHEET, shown.what());
        assertTrue(shown.end(5));
        assertEquals(Shown.What.NOTHING, shown.what());
        pairing(6);
        shown.go(Shown.What.DIGITS);
        assertFalse("the digits took its place", shown.end(6));
        assertEquals(Shown.What.DIGITS, shown.what());
    }

    /** Allow comes under the number a moment after the question: closed meanwhile, the sheet does not come back. */
    @Test
    public void whatWasOnItsWayForASheetThePersonClosedOpensNothing() {
        question(4);
        assertFalse(shown.isClosed(4));
        assertTrue(shown.press(4, "close"));
        assertTrue(shown.isClosed(4));
        assertFalse("no sheet has no number", shown.isClosed(0));
        assertFalse(shown.sheet(4, true, "rm -r build", false));
        assertEquals(Shown.What.NOTHING, shown.what());
        assertTrue("asked for again", shown.sheet(5, true, "rm -r build", false));
        assertEquals(5, shown.back());
        assertFalse(shown.sheet(5, true, "rm -r build", false));
        assertEquals(0, shown.open());
        assertTrue("one the engine closed, or that was denied, is no such sheet", shown.sheet(6, true, "ls", false));
        assertTrue(shown.press(6, "deny"));
        assertTrue(shown.sheet(6, true, "ls", true));
    }

    /** A refused question stays until the engine says how it went. */
    @Test
    public void aDeniedQuestionStaysAndADeniedPairingGoes() {
        question(5);
        assertTrue(shown.press(5, "deny"));
        assertEquals(Shown.What.SHEET, shown.what());
        assertTrue(shown.press(5, "close"));
        assertEquals(Shown.What.NOTHING, shown.what());
        pairing(6);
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
        pairing(9);
        assertEquals("the sheet that is closed by it", 9, shown.back());
        assertEquals(Shown.What.NOTHING, shown.what());
    }

    /** What the settings opened leads back to them, and what the page opened to the page. */
    @Test
    public void backLeadsToWhereAScreenWasOpenedFrom() {
        Shown.What[] opened = {Shown.What.FORM, Shown.What.ARENA, Shown.What.ABOUT};
        for (Shown.What each : opened) {
            shown.go(each);
            assertEquals(0, shown.back());
            assertEquals("from the page", Shown.What.NOTHING, shown.what());
            shown.go(Shown.What.SETTINGS);
            shown.go(each);
            assertEquals(0, shown.back());
            assertEquals("from the settings", Shown.What.SETTINGS, shown.what());
            assertEquals(0, shown.back());
            assertEquals(Shown.What.NOTHING, shown.what());
        }
        shown.go(Shown.What.SETTINGS);
        shown.go(Shown.What.ABOUT);
        shown.go(Shown.What.LICENCES);
        Shown.What[] way = {Shown.What.ABOUT, Shown.What.SETTINGS, Shown.What.NOTHING};
        for (Shown.What each : way) {
            assertEquals(0, shown.back());
            assertEquals(each, shown.what());
        }
        shown.go(Shown.What.SETTINGS);
        shown.go(Shown.What.FORM);
        shown.go(Shown.What.CAMERA);
        assertEquals(0, shown.back());
        assertEquals(Shown.What.FORM, shown.what());
        assertEquals(0, shown.back());
        assertEquals(Shown.What.SETTINGS, shown.what());
    }

    /** Close on the digits ends the pairing, and what was on its way of it draws nothing until the next code. */
    @Test
    public void whatIsSaidOfAClosedPairingIsPassedOverUntilTheNextCode() {
        shown.code();
        assertTrue(shown.pairing(false));
        assertEquals(Shown.What.DIGITS, shown.what());
        assertTrue("the engine is to be told", shown.leavesPairing());
        shown.go(Shown.What.NOTHING);
        assertFalse("once", shown.leavesPairing());
        assertFalse("waits", shown.pairing(false));
        assertFalse("failed", shown.pairing(true));
        assertEquals(Shown.What.NOTHING, shown.what());
        shown.code();
        assertTrue("a text that is no code is answered with no sheet before it", shown.pairing(true));
        assertEquals(Shown.What.DIGITS, shown.what());
    }

    @Test
    public void aPairingThatEndedIsNotEndedOnceMore() {
        shown.pairing(false);
        shown.pairing(true);
        assertFalse(shown.leavesPairing());
        shown.go(Shown.What.FORM);
        assertTrue("what comes later is shown", shown.pairing(true));
    }

    @Test
    public void aCertificateIsLookedAtOverTheScreenThatWantsIt() {
        shown.go(Shown.What.SETTINGS);
        assertFalse("nobody wants one", shown.cert(Shown.What.CERT));
        Shown.What[] both = {Shown.What.ARENA, Shown.What.CONNECTION};
        for (Shown.What each : both) {
            shown.go(Shown.What.SETTINGS);
            shown.go(each);
            assertTrue(shown.cert(Shown.What.PASTE));
            assertTrue("read", shown.cert(Shown.What.CERT));
            assertTrue(shown.isIn(each));
            assertEquals(0, shown.back());
            assertEquals(each, shown.what());
            assertTrue(shown.isIn(each));
            assertEquals(0, shown.back());
            assertEquals("where it was opened from", Shown.What.SETTINGS, shown.what());
            assertFalse(shown.isIn(each));
        }
    }

    @Test
    public void anEngineThatBeganAnewKnowsNothingOfWhatWasOpen() {
        question(4);
        assertTrue(shown.press(4, "allow"));
        shown.anew();
        assertEquals(Shown.What.NOTHING, shown.what());
        assertFalse(shown.take(4));
        shown.pairing(false);
        shown.anew();
        assertEquals(Shown.What.NOTHING, shown.what());
        assertFalse("of the pairing before", shown.pairing(false));
        shown.go(Shown.What.SETTINGS);
        shown.anew();
        assertEquals("the shell's own", Shown.What.SETTINGS, shown.what());
        shown.go(Shown.What.ARENA);
        assertTrue(shown.cert(Shown.What.CERT));
        shown.anew();
        assertEquals("the certificate is not with the engine any more", Shown.What.ARENA, shown.what());
    }

    /** What stands on these is a secret for a while: it is in no picture of the screen. */
    @Test
    public void pairingAndSigningInAreForNobodysPicture() {
        for (Shown.What each : Shown.What.values()) {
            if (each == Shown.What.SHEET) continue;
            shown.go(each);
            boolean secret =
                    each == Shown.What.FORM
                            || each == Shown.What.CAMERA
                            || each == Shown.What.DIGITS
                            || each == Shown.What.ARENA
                            || each == Shown.What.PASTE
                            || each == Shown.What.CERT;
            assertEquals(each.name(), secret, shown.isSecret());
            assertFalse(each.name(), shown.isQuestion());
        }
        pairing(5);
        assertTrue(shown.isSecret());
        assertFalse(shown.isQuestion());
        question(6);
        assertFalse(shown.isSecret());
        assertTrue(shown.isQuestion());
    }
}
