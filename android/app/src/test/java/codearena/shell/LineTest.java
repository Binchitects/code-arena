package codearena.shell;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import java.io.IOException;
import java.math.BigDecimal;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.Base64;
import java.util.List;
import org.junit.Test;

public class LineTest {
    private static String text(byte[] line) {
        return new String(line, StandardCharsets.UTF_8);
    }

    /** The examples of the protocol's own list, which the program and the engine read too, without their blanks. */
    private static List<String> examples(String name) throws IOException {
        Path file = Path.of("../../crates/ca-cli/tests/fixtures/phone/" + name + ".jsonl");
        String before = "{\"way\":\"shell>engine\",\"m\":";
        List<String> all = new ArrayList<>();
        for (String line : Files.readAllLines(file)) {
            String tight = line.replace("\": ", "\":").replace(", \"", ",\"").trim();
            if (tight.startsWith(before)) all.add(tight.substring(before.length(), tight.length() - 1));
        }
        return all;
    }

    private static void isAnExample(String name, byte[] line) throws IOException {
        assertTrue(text(line) + " is not in " + examples(name), examples(name).contains(text(line)));
    }

    /** What stands behind "name" in the first example. */
    private static String field(String type, String name) throws IOException {
        String line = examples(type).get(0);
        int from = line.indexOf("\"" + name + "\":\"") + name.length() + 4;
        return line.substring(from, line.indexOf('"', from));
    }

    @Test
    public void whatTheShellSaysIsWhatTheProtocolShows() throws IOException {
        isAnExample("shell_front", Line.of("shell_front").put("front", true).bytes());
        isAnExample("shell_sheet", Line.of("shell_sheet").put("sheet", 4).put("press", "allow").bytes());
        isAnExample("shell_code", Line.code(field("shell_code", "text")));
        isAnExample("shell_link", Line.link("codearena://waiting"));
        byte[] who = Base64.getDecoder().decode(field("shell_keys", "who"));
        byte[] yes = Base64.getDecoder().decode(field("shell_keys", "yes"));
        assertEquals(91, who.length);
        isAnExample("shell_keys", Line.keys(who, yes));
        // A phone with no screen lock has no key for a yes.
        isAnExample("shell_keys", Line.keys(who, null));
        isAnExample("shell_pairing_end", Line.of("shell_pairing_end").bytes());
        isAnExample("shell_network", Line.of("shell_network").put("up", true).bytes());
        isAnExample("shell_locked", Line.of("shell_locked").put("locked", true).bytes());
        isAnExample("shell_again", Line.of("shell_again").bytes());
        isAnExample("shell_watch_ended", Line.of("shell_watch_ended").bytes());
        isAnExample("shell_setting", Line.of("shell_setting").put("name", "newer").put("on", false).bytes());
        isAnExample("shell_shared", Line.shared(field("shell_shared", "text")));
        isAnExample("shell_forget", Line.forget("computer", field("shell_forget", "id")));
        isAnExample("shell_forget", Line.forget("everything", ""));
    }

    /** What is secret is in none of these lines: it goes beside them. */
    @Test
    public void whatSigningInSaysIsWhatTheProtocolShows() throws IOException {
        String url = field("shell_signin", "url");
        String address = field("shell_signin", "address");
        isAnExample("shell_signin", Line.signin(url, address, null, "sara", Line.dollars("10")));
        isAnExample("shell_signin_code", Line.of("shell_signin_code").bytes());
        isAnExample("shell_signin_end", Line.of("shell_signin_end").bytes());
        isAnExample("shell_signin_form", Line.of("shell_signin_form").bytes());
        isAnExample("shell_key", Line.key(url, address, null));
        String sha256 = field("shell_ca", "sha256");
        isAnExample("shell_ca", Line.of("shell_ca").put("sha256", sha256).put("trust", true).bytes());
        // An Arena whose name the phone finds by itself has no IP address.
        assertEquals("{\"type\":\"shell_key\",\"url\":\"llm.example\"}", text(Line.key("llm.example", null, null)));
    }

    /** A certificate's own bytes go beside the line too: a private key may be among them by mistake. */
    @Test
    public void whatConnectionSaysIsWhatTheProtocolShows() throws IOException {
        String home = "https://arena.invalid";
        String sha256 = field("shell_cert_use", "sha256");
        String address = field("shell_connection", "address");
        isAnExample("shell_signin", Line.signin(home, address, sha256, "sara", Line.dollars("10")));
        isAnExample("shell_key", Line.key(home, "", "none"));
        isAnExample("shell_place", Line.place(field("shell_place", "url")));
        isAnExample("shell_cert", Line.cert(""));
        isAnExample("shell_cert", Line.cert(home));
        isAnExample("shell_cert_use", Line.certUse(sha256, true));
        isAnExample("shell_cert_use", Line.certUse(sha256, false));
        isAnExample("shell_cert_none", Line.of("shell_cert_none").bytes());
        isAnExample("shell_connection", Line.connection(address, sha256, false));
        isAnExample("shell_connection", Line.connection(null, "none", true));
        isAnExample("shell_connection", Line.connection("", null, false));
        isAnExample("shell_connection", Line.connection(null, "theirs", false));
    }

    @Test
    public void aFieldLongerThanTheEngineTakesIsNotSaid() {
        String longer = new String(new char[513]).replace('\0', 'a');
        BigDecimal ten = BigDecimal.TEN;
        assertNotNull(Line.signin(longer.substring(1), null, null, "sara", ten));
        assertNull(Line.signin(longer, null, null, "sara", ten));
        assertNull(Line.signin("llm.example", longer.substring(0, 65), null, "sara", ten));
        assertNull(Line.signin("llm.example", null, null, longer, ten));
        assertNull(Line.key(longer, null, null));
        assertNull(Line.key("llm.example", longer.substring(0, 65), null));
        assertNull(Line.place(longer));
        assertEquals("without the address", "{\"type\":\"shell_cert\"}", text(Line.cert(longer)));
    }

    @Test
    public void aLimitIsDollarsInWhicheverDigits() {
        assertEquals(new BigDecimal("12.5"), Line.dollars(" 12,5 "));
        assertEquals(new BigDecimal("10"), Line.dollars("۱۰"));
        String[] others = {"", "0", "-5", "1e9", "ten", "1.2.3", ".", "1234567890"};
        for (String each : others) assertNull(each, Line.dollars(each));
    }

    @Test
    public void wordsThatAreNoneOrTooManyAreNotShared() {
        assertNull(Line.shared(" \n"));
        String most = new String(new char[64 * 1024]).replace('\0', 'a');
        assertNotNull(Line.shared(most));
        assertNull(Line.shared(most + "a"));
        assertNull("counted in bytes", Line.shared(most.substring(1) + "ت"));
    }

    @Test
    public void everySignOfATextArrives() {
        String line = text(Line.of("t").put("a", "\"\\\n\r\t\u0001 سلام 😀 </script>").bytes());
        assertEquals(
                "{\"type\":\"t\",\"a\":\"\\\"\\\\\\u000a\\u000d\\u0009\\u0001 سلام 😀 </script>\"}", line);
        // Half of a pair of signs is no text: it goes as a question mark, not as bytes nobody can read.
        assertEquals("{\"type\":\"t\",\"a\":\"?\"}", text(Line.of("t").put("a", "\ud83d").bytes()));
    }

    @Test
    public void aCodeOrALinkThatIsNoneIsNotSaid() {
        assertNull(Line.code(""));
        assertNull(Line.code(" \n"));
        StringBuilder long_ = new StringBuilder("CODEARENA1:");
        while (long_.length() <= 1024) long_.append('A');
        assertNull("longer than the engine takes", Line.code(long_.toString()));
        assertNull(Line.link(null));
        assertNull(Line.link("https://example.org/"));
        assertNull(Line.link("codearena:waiting"));
        StringBuilder row = new StringBuilder("codearena://row/");
        while (row.length() <= 512) row.append('a');
        assertNull(Line.link(row.toString()));
    }

    @Test
    public void theEngineIsToldTheFoldersOfTheSystemsCertificatesInTheirOrder() {
        assertEquals(
                "{\"folder\":\"/data/x\",\"certs\":[\"/apex/com.android.conscrypt/cacerts\","
                        + "\"/system/etc/security/cacerts\"],\"name\":\"تلفن\",\"app\":\"2.13.0\",\"android\":\"16\"}",
                text(Line.setup("/data/x", "تلفن", "2.13.0", "16")));
    }

    /** The computer takes 64 bytes of a name, and the name is signed as it is sent. */
    @Test
    public void aLongNameIsCutAtALetter() {
        StringBuilder name = new StringBuilder();
        for (int i = 0; i < 40; i++) name.append('ت');
        String setup = text(Line.setup("/x", name.toString(), "1", "16"));
        assertTrue(setup, setup.contains("\"name\":\"" + name.substring(0, 32) + "\""));
        StringBuilder signs = new StringBuilder("a");
        for (int i = 0; i < 16; i++) signs.append("😀");
        setup = text(Line.setup("/x", signs.toString(), "1", "16"));
        assertTrue(setup, setup.contains("\"name\":\"" + signs.substring(0, 31) + "\""));
    }
}
