package codearena.shell;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

import java.io.IOException;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.Arrays;
import java.util.List;
import org.junit.Test;

public class CertTest {
    /** The certificates of the protocol's own examples, in base64. */
    private static String der(String message, int which) throws IOException {
        Path file = Path.of("../../crates/ca-cli/tests/fixtures/phone/" + message + ".jsonl");
        List<String> lines = Files.readAllLines(file);
        String line = lines.get(which);
        String before = "\"der\": \"";
        int from = line.indexOf(before) + before.length();
        return line.substring(from, line.indexOf('"', from));
    }

    @Test
    public void aServersOwnIsForItsNamesAndMadeByItself() throws IOException {
        Cert own = new Cert("9f9f", "arena.invalid", 1, "own", der("show_cert", 0));
        Cert.Facts facts = own.facts();
        // Of the bytes themselves, whatever number came with them: the engine's own says the same.
        assertEquals("bcb140b32689d51b4cbe6aa97efe68058f1bcc048771725ae2fa8438595511ae", facts.sha256);
        assertEquals(Arrays.asList("arena.invalid", "gateway.arena.invalid"), facts.names);
        assertTrue(facts.itself);
        assertFalse(own.ca);
    }

    @Test
    public void aCaIsShownByItsName() throws IOException {
        Cert ca = new Cert("d983", "Shop CA", 1, "ca", der("show_signin", 2));
        Cert.Facts facts = ca.facts();
        assertEquals(Arrays.asList("Shop CA"), facts.names);
        assertEquals("Code Arena tests: a CA of its own", facts.by);
        assertTrue(facts.itself);
    }

    /** The engine read it and this reader does not: what is known is shown all the same. */
    @Test
    public void whatCannotBeReadIsLeftOut() {
        for (String der : new String[] {"", "AAAA", "no base64"}) {
            Cert.Facts facts = new Cert("9f", "Shop CA", 1, "own", der).facts();
            assertEquals(Arrays.asList("Shop CA"), facts.names);
            assertEquals("", facts.by);
        }
    }

    @Test
    public void aMakerIsCalledByItsOwnName() {
        assertEquals("Shop, the CA", Cert.called("C=NL,O=Shop+CN=Shop\\, the CA"));
        assertEquals("Shop", Cert.called("OU=Till,O=Shop,C=NL"));
        assertEquals("C=NL", Cert.called("C=NL"));
        assertEquals("", Cert.called(""));
        assertEquals("a\\", Cert.called("CN=a\\"));
    }
}
