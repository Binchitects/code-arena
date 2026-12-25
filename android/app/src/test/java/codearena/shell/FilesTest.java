package codearena.shell;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertNull;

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
    }

    @Test
    public void aScriptIsToldAsOne() {
        assertEquals("text/javascript", Files.type("page/assets/a.js"));
        assertEquals("text/html", Files.type("page/phone.html"));
        assertEquals("application/octet-stream", Files.type(""));
    }
}
