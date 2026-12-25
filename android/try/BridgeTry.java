package codearena.shell;

import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.security.KeyPair;
import java.security.KeyPairGenerator;
import java.security.Signature;
import java.security.spec.ECGenParameterSpec;
import java.util.Arrays;
import java.util.Base64;
import java.util.concurrent.BlockingQueue;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;

/**
 * The bridge on a real Java machine, with no phone: every call and every callback, text that is not ASCII both ways, a
 * signature by Java's own keys, an exception thrown in a callback, and a panic, which must come back as words. Run by
 * .github/workflows/android.yml with Engine.java and a library built for Linux with the feature "for-test".
 */
public final class BridgeTry {
    private static final String WORDS = "سلام، 😀 – \"ü\"";
    private static final BlockingQueue<String> page = new LinkedBlockingQueue<>();
    private static final BlockingQueue<String> shell = new LinkedBlockingQueue<>();
    private static final AtomicBoolean throwsNext = new AtomicBoolean();

    public static void main(String[] args) throws Exception {
        KeyPairGenerator maker = KeyPairGenerator.getInstance("EC");
        maker.initialize(new ECGenParameterSpec("secp256r1"));
        KeyPair who = maker.generateKeyPair();
        Path folder = Files.createTempDirectory("bridge-try");
        String setup = "{\"folder\":\"" + folder + "\",\"name\":\"" + "تلفن" + "\",\"app\":\"0.0.1\"}";

        try {
            Engine.start(bytes("not json"), new Calls(who));
            throw new AssertionError("started with nonsense");
        } catch (IllegalStateException e) {
            check(e.getMessage() != null && !e.getMessage().isEmpty(), "why it did not start");
        }
        Engine.start(bytes(setup), new Calls(who));
        // The shell's first line: its public keys, as Java writes one (SPKI in DER, the 91 bytes the protocol asks for).
        byte[] spki = who.getPublic().getEncoded();
        check(spki.length == 91, "a P-256 key's SPKI");
        String key = Base64.getEncoder().encodeToString(spki);
        Engine.shell(bytes("{\"type\":\"shell_keys\",\"who\":\"" + key + "\"}"), null);
        Engine.page(bytes("{\"type\":\"page_ready\"}"));
        await(page, "\"app_state\"");
        // Text that is not ASCII goes in as the shell's line and comes back as the page's.
        Engine.shell(bytes("{\"type\":\"shell_shared\",\"text\":" + quoted(WORDS) + "}"), null);
        check(await(page, "\"app_words\"").contains(quoted(WORDS)), "words both ways");
        Engine.shell(bytes("{\"type\":\"shell_key\",\"url\":\"x.example\"}"), bytes("a key"));
        await(shell, "\"show_signin\"");
        // An exception in a callback ends nothing.
        throwsNext.set(true);
        Engine.page(bytes("{\"type\":\"page_open\",\"what\":\"about\"}"));
        await(shell, "\"show_screen\"");
        Engine.page(bytes("{\"type\":\"page_open\",\"what\":\"pair\"}"));
        await(shell, "\"pair\"");
        // sign and wrap, there and back.
        Engine.callsForTest();
        String said = await(page, "\"app_note\"");
        String text = said.substring(said.indexOf("\"text\":\"") + 8);
        String signed = text.substring(0, text.indexOf(' '));
        byte[] words = bytes("code-arena, سلام 😀");
        Signature check = Signature.getInstance("SHA256withECDSA");
        check.initVerify(who.getPublic());
        check.update(words);
        check(check.verify(Base64.getDecoder().decode(signed)), "the signature");
        check(text.contains(new String(words, StandardCharsets.UTF_8)), "what was closed is opened");
        // One that throws where a signature is asked is a no, and nothing hangs.
        throwsNext.set(true);
        Engine.callsForTest();
        await(page, "\"text\":\" ");
        // A panic comes back as words, and the engine is there again.
        Engine.panicForTest();
        check(await(shell, "\"show_fault\"").contains("\"down\":false"), "it started once more");
        Engine.page(bytes("{\"type\":\"page_ready\"}"));
        await(page, "\"app_state\"");
        Engine.stop();
        Engine.stop();
        Engine.page(bytes("{\"type\":\"page_ready\"}"));
        System.out.println("the bridge holds");
    }

    private static final class Calls implements Engine.Calls {
        private final KeyPair who;

        Calls(KeyPair who) {
            this.who = who;
        }

        @Override
        public void toPage(byte[] lines) {
            page.addAll(Arrays.asList(new String(lines, StandardCharsets.UTF_8).split("\n")));
        }

        @Override
        public void toShell(byte[] line) {
            shell.add(new String(line, StandardCharsets.UTF_8));
            if (throwsNext.getAndSet(false)) throw new IllegalArgumentException("on purpose");
        }

        @Override
        public void sign(long ask, String key, long sheet, byte[] text) {
            if (throwsNext.getAndSet(false)) throw new IllegalArgumentException("on purpose");
            try {
                Signature s = Signature.getInstance("SHA256withECDSA");
                s.initSign(who.getPrivate());
                s.update(text);
                boolean asked = key.equals("who") && sheet == 0;
                Engine.give(ask, asked ? s.sign() : null, asked ? "" : "person");
            } catch (java.security.GeneralSecurityException e) {
                Engine.give(ask, null, "fault");
            }
        }

        @Override
        public void wrap(long ask, boolean open, byte[] bytes) {
            byte[] turned = new byte[bytes.length];
            for (int i = 0; i < bytes.length; i++) turned[i] = (byte) ~bytes[i];
            Engine.give(ask, turned, null);
        }
    }

    private static String await(BlockingQueue<String> lines, String part) throws InterruptedException {
        while (true) {
            String line = lines.poll(60, TimeUnit.SECONDS);
            if (line == null) throw new AssertionError("it did not come: " + part);
            if (line.contains(part)) return line;
        }
    }

    private static void check(boolean holds, String what) {
        if (!holds) throw new AssertionError(what);
    }

    private static byte[] bytes(String text) {
        return text.getBytes(StandardCharsets.UTF_8);
    }

    private static String quoted(String text) {
        return "\"" + text.replace("\"", "\\\"") + "\"";
    }
}
