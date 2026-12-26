package codearena.shell;

import java.security.GeneralSecurityException;
import java.security.Key;
import java.util.Arrays;
import javax.crypto.AEADBadTagException;
import javax.crypto.Cipher;
import javax.crypto.spec.GCMParameterSpec;

/** Bytes closed by an AES key: twelve bytes that are new each time, then what AES-GCM gives. No Android in it. */
final class Closed {
    private static final String KIND = "AES/GCM/NoPadding";
    private static final int NEW = 12;
    private static final int TAG = 16;

    private Closed() {}

    static byte[] close(Key key, byte[] plain) throws GeneralSecurityException {
        Cipher cipher = Cipher.getInstance(KIND);
        // The keystore chooses the twelve bytes and takes none from outside.
        cipher.init(Cipher.ENCRYPT_MODE, key);
        byte[] first = cipher.getIV();
        if (first.length != NEW) throw new GeneralSecurityException("twelve bytes were wanted");
        byte[] rest = cipher.doFinal(plain);
        byte[] all = Arrays.copyOf(first, NEW + rest.length);
        System.arraycopy(rest, 0, all, NEW, rest.length);
        return all;
    }

    /** Throws AEADBadTagException for what is changed, cut or another key's. */
    static byte[] open(Key key, byte[] closed) throws GeneralSecurityException {
        if (closed.length < NEW + TAG) throw new AEADBadTagException("too short");
        Cipher cipher = Cipher.getInstance(KIND);
        cipher.init(Cipher.DECRYPT_MODE, key, new GCMParameterSpec(TAG * 8, closed, 0, NEW));
        return cipher.doFinal(closed, NEW, closed.length - NEW);
    }
}
