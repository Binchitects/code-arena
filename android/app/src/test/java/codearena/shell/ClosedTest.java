package codearena.shell;

import static org.junit.Assert.assertArrayEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertThrows;

import java.nio.charset.StandardCharsets;
import java.security.GeneralSecurityException;
import java.util.Arrays;
import javax.crypto.KeyGenerator;
import javax.crypto.SecretKey;
import org.junit.Test;

public class ClosedTest {
    private static final byte[] PLAIN = "a key made for a test".getBytes(StandardCharsets.UTF_8);

    private static SecretKey key() throws GeneralSecurityException {
        KeyGenerator maker = KeyGenerator.getInstance("AES");
        maker.init(256);
        return maker.generateKey();
    }

    @Test
    public void whatWasClosedIsOpenedByTheSameKeyAndIsNeverTheSameTwice() throws GeneralSecurityException {
        SecretKey key = key();
        byte[] closed = Closed.close(key, PLAIN);
        assertArrayEquals(PLAIN, Closed.open(key, closed));
        assertFalse(Arrays.equals(closed, Closed.close(key, PLAIN)));
        assertFalse(new String(closed, StandardCharsets.ISO_8859_1).contains("made for"));
        assertArrayEquals(new byte[0], Closed.open(key, Closed.close(key, new byte[0])));
    }

    @Test
    public void whatWasChangedOrCutOrIsAnotherKeysIsNotOpened() throws GeneralSecurityException {
        SecretKey key = key();
        SecretKey other = key();
        byte[] closed = Closed.close(key, PLAIN);
        for (int i = 0; i < closed.length; i++) {
            byte[] changed = closed.clone();
            changed[i] ^= 1;
            assertThrows(GeneralSecurityException.class, () -> Closed.open(key, changed));
        }
        for (int i = 0; i < closed.length; i++) {
            byte[] part = Arrays.copyOf(closed, i);
            assertThrows(GeneralSecurityException.class, () -> Closed.open(key, part));
        }
        assertThrows(GeneralSecurityException.class, () -> Closed.open(other, closed));
    }
}
