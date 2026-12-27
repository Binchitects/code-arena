package codearena.shell;

import static org.junit.Assert.assertArrayEquals;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertSame;
import static org.junit.Assert.assertTrue;

import org.junit.Test;

public class WayTest {
    private final Way way = new Way();
    private final Cert shop = new Cert("9f9f", "Shop CA", 1, "ca", "");
    private final Cert home = new Cert("a1a1", "arena.home", 1, "own", "");

    @Test
    public void whatNobodyChangedIsNotSaid() {
        assertEquals("", way.line());
        assertEquals("", way.from());
        way.knows("192.168.1.20", shop, "SHOP-PC", "");
        assertEquals("192.168.1.20 \u00b7 Shop CA", way.line());
        assertEquals("SHOP-PC", way.from());
        way.types("192.168.1.20");
        assertNull(way.saidAddress());
        assertNull(way.saidCert());
        assertEquals("SHOP-PC", way.from());
    }

    @Test
    public void whatThePersonChangedIsSaidAndStays() {
        way.types("10.0.0.7");
        way.uses(home);
        way.knows("192.168.1.20", shop, "SHOP-PC", "SHOP-PC");
        assertEquals("10.0.0.7 \u00b7 arena.home", way.line());
        assertEquals("10.0.0.7", way.saidAddress());
        assertEquals("a1a1", way.saidCert());
        assertEquals("the computer brought none of it", "", way.from());
        way.types("192.168.1.20");
        assertNull("as it was", way.saidAddress());
        way.types("");
        assertEquals("emptied", "", way.saidAddress());
        way.counts();
        assertNull(way.saidAddress());
        assertNull(way.saidCert());
        assertEquals("arena.home", way.line());
    }

    @Test
    public void onlyACertificateThePersonSaidYesToBearsTheSignOfIt() {
        Cert theirs = new Cert("9f9f", "Shop CA", 1, "ca", "", "SHOP-PC");
        assertEquals("", way.brought());
        way.knows("192.168.1.20", theirs, "SHOP-PC", "");
        assertEquals("SHOP-PC", way.brought());
        // The engine says whose the certificate is, also when the address beside it is the person's.
        way.knows("10.0.0.7", theirs, "", "");
        assertEquals("SHOP-PC", way.brought());
        way.uses(home);
        assertEquals("", way.brought());
        Way own = new Way();
        own.knows("", home, "", "");
        assertEquals("", own.brought());
    }

    @Test
    public void aFieldThatWasEmptyAndIsEmptyIsNotSaid() {
        way.types("10.");
        way.types("");
        assertNull(way.saidAddress());
    }

    @Test
    public void aCertificateTakenAwayCanBeHadBackFromTheComputer() {
        way.knows("", shop, "SHOP-PC", "");
        way.takesAway();
        assertNull(way.cert);
        assertEquals("none", way.saidCert());
        assertEquals("SHOP-PC", way.offer);
        way.usesTheirs();
        assertTrue(way.isTheirs());
        assertEquals("theirs", way.saidCert());
        assertEquals("SHOP-PC", way.line());
        way.uses(home);
        way.takesAway();
        assertEquals("none", way.saidCert());
        assertEquals("", way.line());
    }

    @Test
    public void whatWasChosenIsForgottenWithItsScreen() {
        way.uses(home);
        way.open = true;
        assertTrue(way.isChanged());
        assertTrue("the engine is told", way.leaves());
        assertFalse(way.isChanged());
        assertNull(way.cert);
        assertNull(way.saidCert());
        assertFalse(way.open);
        way.knows("", shop, "", "");
        way.leaves();
        assertSame("the one that counts stays", shop, way.cert);
    }

    @Test
    public void namesAreOfTheAddressThatStandsThereNow() {
        assertFalse("nothing to ask", way.asks(""));
        assertTrue(way.asks("arena.home"));
        assertFalse("asked already", way.asks("arena.home"));
        assertTrue(way.asks("arena.house"));
        assertFalse("late", way.names("arena.home", "arena.home", "gateway.arena.home", "", "", ""));
        assertEquals("", way.name);
        assertTrue(way.names("arena.house", "arena.house", "gateway.arena.house", "", "", ""));
        assertEquals("gateway.arena.house", way.gateway);
        assertTrue(way.asks("https://10.0.0.7"));
        assertEquals("", way.name);
        assertTrue(way.names("https://10.0.0.7", "", "", "", "Give its name.", "10.0.0.7"));
        assertEquals("10.0.0.7", way.number);
    }

    @Test
    public void anIpAddressIsReadAsTheEngineReadsIt() {
        String[] right = {
            "", "192.168.1.20", "0.0.0.0", "255.255.255.255", "::", "::1", "fd00::a1", "fe80:1:2:3:4:5:6:7",
            "::ffff:10.0.0.7", "1::", "2001:DB8::7"
        };
        for (String each : right) assertEquals(each, Way.number(" " + each + " "));
        assertEquals("fd00::a1", Way.number("[fd00::a1]"));
        assertEquals("192.168.1.20", Way.number("۱۹۲.۱۶۸.۱.۲۰"));
        String[] wrong = {
            "arena.home", "192.168.1", "192.168.1.256", "192.168.01.20", "192.168.1.20:443", "1.2.3.4.5", "...",
            "1:2", "1:2:3:4:5:6:7:8:9",
            "::1::", ":::", "12345::", "g::1", "10.0.0.7::", "fe80::1%wlan0", "1:2:3:4:5:6:7::8"
        };
        for (String each : wrong) assertNull(each, Way.number(each));
        way.types("home");
        assertFalse(way.isRight());
    }

    @Test
    public void aNumberIsTakenOutOfAnAddress() {
        assertArrayEquals(new String[] {"https://", ""}, Way.nameless("192.168.1.20"));
        assertArrayEquals(new String[] {"https://", ":8443"}, Way.nameless(" 192.168.1.20:8443 "));
        assertArrayEquals(new String[] {"https://", ":8443/ui"}, Way.nameless("https://192.168.1.20:8443/ui"));
        assertArrayEquals(new String[] {"http://", ":80"}, Way.nameless("http://[fd00::a1]:80"));
        assertArrayEquals(new String[] {"https://", ""}, Way.nameless("fd00::a1"));
    }
}
