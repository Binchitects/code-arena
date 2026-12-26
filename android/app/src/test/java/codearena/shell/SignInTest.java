package codearena.shell;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

import org.junit.Test;

public class SignInTest {
    private final SignIn signin = new SignIn();

    @Test
    public void theComputersWordsFillWhatIsEmptyAndNothingElse() {
        assertFalse("the picture stays", signin.heard("ready", "https://llm.example", "192.168.1.20", ""));
        assertEquals("https://llm.example", signin.url);
        assertEquals("192.168.1.20", signin.address);
        SignIn typed = new SignIn();
        typed.url = "other.example";
        typed.heard("ready", "https://llm.example", "192.168.1.20", "");
        assertEquals("other.example", typed.url);
        assertEquals("another Arena's address is not this one's", "", typed.address);
    }

    @Test
    public void aSignInGoesThroughTheCodeToItsEnd() {
        signin.user = "sara";
        signin.begins();
        assertEquals(SignIn.Step.WORKING, signin.step);
        assertFalse(signin.heard("working", "", "", ""));
        assertTrue(signin.heard("code", "", "", "Give the code."));
        assertEquals(SignIn.Step.CODE, signin.step);
        // The form's words from the computer come late: the code stays asked for.
        assertFalse(signin.heard("ready", "https://llm.example", "", ""));
        assertEquals(SignIn.Step.CODE, signin.step);
        assertEquals("Give the code.", signin.text);
        assertTrue(signin.heard("working", "", "", ""));
        assertTrue(signin.heard("done", "", "", ""));
        assertEquals(SignIn.Step.DONE, signin.step);
        signin.opens();
        assertEquals("the next one", SignIn.Step.FORM, signin.step);
        assertEquals("sara", signin.user);
    }

    @Test
    public void whatFailedSaysWhyAndKeepsWhatWasTyped() {
        signin.url = "llm.example";
        signin.begins();
        assertTrue(signin.heard("failed", "", "", "The user name or the password is not right."));
        assertEquals(SignIn.Step.FORM, signin.step);
        assertEquals("The user name or the password is not right.", signin.text);
        assertEquals("llm.example", signin.url);
    }

    /** The screen is left while Arena is asked: the engine is told once, and the next one begins with the form. */
    @Test
    public void whatGoesOnIsGivenUpWhenItsScreenIsLeft() {
        assertFalse("nothing went on", signin.leaves());
        signin.user = "sara";
        signin.begins();
        signin.looks("9f9f", "Shop CA", "Nobody on this phone knows this CA.");
        assertEquals("9f9f", signin.sha256);
        assertTrue(signin.leaves());
        assertFalse("once", signin.leaves());
        signin.opens();
        assertEquals(SignIn.Step.FORM, signin.step);
        assertEquals("sara", signin.user);
        // What was on its way of it.
        for (String late : new String[] {"working", "code", "failed", "ca"}) assertTrue(late, signin.passes(late));
        assertFalse("it went through before it was left", signin.passes("done"));
        assertFalse("the form's words", signin.passes("ready"));
        signin.begins();
        assertFalse("the next one", signin.passes("working"));
        signin.ends();
        assertFalse(signin.leaves());
        assertEquals(SignIn.Step.FORM, signin.step);
        signin.opens();
        assertEquals("", signin.text);
    }

    /** Signing out is said by the same message, and is nobody's signing-in. */
    @Test
    public void signedOutTheFormIsThereAgain() {
        signin.ends();
        signin.heard("working", "", "", "");
        assertEquals(SignIn.Step.WORKING, signin.step);
        assertTrue(signin.heard("ready", "", "", "Signed out."));
        assertEquals(SignIn.Step.FORM, signin.step);
        assertEquals("Signed out.", signin.text);
        assertFalse(signin.heard("something new", "", "", ""));
    }
}
