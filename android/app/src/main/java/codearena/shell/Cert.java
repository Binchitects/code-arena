package codearena.shell;

import java.io.ByteArrayInputStream;
import java.security.MessageDigest;
import java.security.NoSuchAlgorithmException;
import java.security.cert.CertificateException;
import java.security.cert.CertificateFactory;
import java.security.cert.X509Certificate;
import java.util.ArrayList;
import java.util.Base64;
import java.util.Collection;
import java.util.List;
import java.util.Locale;
import javax.security.auth.x500.X500Principal;

/**
 * A certificate for Arena, as the engine says it, and what stands in it for the person to look at. The engine alone
 * decides whether it counts, and for whom. No Android in it.
 */
final class Cert {
    /** The kinds of the subject's other names that are shown: a name of a server, and an IP address. */
    private static final int DNS = 2;

    private static final int IP = 7;

    final String sha256;

    /** The name it gives itself, which anybody can choose; none: empty. */
    final String name;

    /** The last moment it is good, in milliseconds since 1970. */
    final long until;

    /** A CA, which vouches for others; else a server's own, which counts as exactly itself. */
    final boolean ca;

    /** The computer that brought it, by its name; empty: the person gave it, or said yes to it. */
    final String from;

    private final String der;

    /** der: its bytes in base64. */
    Cert(String sha256, String name, long until, String kind, String der) {
        this(sha256, name, until, kind, der, "");
    }

    Cert(String sha256, String name, long until, String kind, String der, String from) {
        this.sha256 = sha256;
        this.name = name;
        this.until = until;
        this.ca = kind.equals("ca");
        this.der = der;
        this.from = from;
    }

    /** Whom it is for, and who made it: empty where that cannot be read. itself: nobody else made it. */
    static final class Facts {
        /** Worked out here, of the bytes the rest is read from. */
        String sha256;

        final List<String> names = new ArrayList<>();
        String by = "";
        boolean itself;
    }

    /** Read out of its bytes with Java's own reader. */
    Facts facts() {
        Facts facts = new Facts();
        facts.sha256 = sha256;
        try {
            CertificateFactory reader = CertificateFactory.getInstance("X.509");
            byte[] bytes = Base64.getDecoder().decode(der);
            StringBuilder number = new StringBuilder();
            for (byte each : MessageDigest.getInstance("SHA-256").digest(bytes)) {
                number.append(String.format(Locale.ROOT, "%02x", each));
            }
            facts.sha256 = number.toString();
            X509Certificate read = (X509Certificate) reader.generateCertificate(new ByteArrayInputStream(bytes));
            X500Principal subject = read.getSubjectX500Principal();
            X500Principal issuer = read.getIssuerX500Principal();
            facts.itself = subject.equals(issuer);
            facts.by = called(issuer.getName(X500Principal.RFC2253));
            Collection<List<?>> others = ca ? null : read.getSubjectAlternativeNames();
            if (others != null) {
                for (List<?> each : others) {
                    Object kind = each.get(0);
                    boolean shown = kind.equals(DNS) || kind.equals(IP);
                    if (shown && each.get(1) instanceof String) facts.names.add((String) each.get(1));
                }
            }
        } catch (CertificateException | NoSuchAlgorithmException | RuntimeException e) {
            // The engine has read it: what this reader does not know is left out.
        }
        if (facts.names.isEmpty() && !name.isEmpty()) facts.names.add(name);
        return facts;
    }

    /** The common name in a name as RFC 2253 writes it, else the organisation's, else all of it. */
    static String called(String whole) {
        String organisation = "";
        for (String each : parts(whole)) {
            int at = each.indexOf('=');
            if (at < 0) continue;
            String key = each.substring(0, at).trim();
            String value = plain(each.substring(at + 1));
            if (value.isEmpty()) continue;
            if (key.equalsIgnoreCase("CN")) return value;
            if (key.equalsIgnoreCase("O") && organisation.isEmpty()) organisation = value;
        }
        return organisation.isEmpty() ? whole : organisation;
    }

    /** Taken apart at each comma and plus that is not part of a value. */
    private static List<String> parts(String whole) {
        List<String> all = new ArrayList<>();
        int from = 0;
        for (int i = 0; i < whole.length(); i++) {
            char c = whole.charAt(i);
            if (c == '\\') {
                i++;
            } else if (c == ',' || c == '+') {
                all.add(whole.substring(from, i));
                from = i + 1;
            }
        }
        all.add(whole.substring(from));
        return all;
    }

    private static String plain(String value) {
        StringBuilder all = new StringBuilder();
        for (int i = 0; i < value.length(); i++) {
            char c = value.charAt(i);
            if (c == '\\' && i + 1 < value.length()) c = value.charAt(++i);
            all.append(c);
        }
        return all.toString().trim();
    }
}
