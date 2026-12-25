package codearena.shell;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import org.junit.Test;

public class FilesTest {
    @Test
    public void thePageHasItsOwnFilesAndNothingElse() {
        assertEquals("page/phone.html", Files.asset(Files.START));
        assertEquals("page/assets/phone-B1_x.js", Files.asset(Files.ORIGIN + "/assets/phone-B1_x.js"));
        String[] others = {
            "https://example.org/phone.html",
            Files.ORIGIN,
            Files.ORIGIN + "/",
            Files.ORIGIN + ".example.org/phone.html",
            Files.ORIGIN + "/../AndroidManifest.xml",
            Files.ORIGIN + "//phone.html",
            Files.ORIGIN + "/a%2e%2e/b",
            Files.ORIGIN + "/phone.html?x=1",
            "file:///android_asset/page/phone.html",
        };
        for (String url : others) assertNull(url, Files.asset(url));
        // A page may keep its place behind a # (its own back): that names no other file.
        assertEquals("page/phone.html", Files.asset(Files.START + "#/../x"));
    }

    /** The channel is made for the page alone, and not again when the page only turned a leaf of its own. */
    @Test
    public void onlyThePageIsThePage() {
        assertTrue(Files.isPage(Files.START));
        assertTrue(Files.isPage(Files.START + "#row"));
        String[] others = {
            null, "about:blank", Files.ORIGIN + "/", Files.START + "x", "https://example.org/phone.html",
        };
        for (String url : others) assertFalse(url, Files.isPage(url));
    }

    /** Sent beside the page's own policy, so that neither can be lost without the other holding. */
    @Test
    public void thePageMayReachNothing() {
        assertTrue(Files.POLICY.startsWith("default-src 'none'; script-src 'self'; "));
        assertTrue(Files.POLICY.contains("worker-src 'none'"));
        assertTrue(Files.POLICY.contains("form-action 'none'"));
        assertFalse(Files.POLICY.contains("http"));
        assertFalse(Files.POLICY.contains("connect-src"));
        assertFalse(Files.POLICY.contains("unsafe-eval"));
    }

    @Test
    public void anOldWebViewIsKnownByItsNumber() {
        assertTrue(Files.tooOld("110.0.5481.65"));
        assertFalse(Files.tooOld("111.0.5563.116"));
        assertFalse(Files.tooOld("146.0.1"));
        // One that says nothing we can read is tried.
        assertFalse(Files.tooOld("next"));
        assertFalse(Files.tooOld(null));
    }

    @Test
    public void aScriptIsToldAsOne() {
        assertEquals("text/javascript", Files.type("page/assets/a.js"));
        assertEquals("text/html", Files.type("page/phone.html"));
        assertEquals("application/octet-stream", Files.type(""));
    }
}
