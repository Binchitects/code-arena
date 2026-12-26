package codearena.shell;

import android.app.Activity;
import android.app.KeyguardManager;
import android.content.Context;
import android.content.pm.PackageManager;
import android.hardware.biometrics.BiometricManager;
import android.hardware.biometrics.BiometricPrompt;
import android.os.CancellationSignal;
import android.security.keystore.KeyGenParameterSpec;
import android.security.keystore.KeyPermanentlyInvalidatedException;
import android.security.keystore.KeyProperties;
import android.util.Log;
import java.io.IOException;
import java.security.GeneralSecurityException;
import java.security.Key;
import java.security.KeyPairGenerator;
import java.security.KeyStore;
import java.security.PrivateKey;
import java.security.ProviderException;
import java.security.Signature;
import java.security.UnrecoverableKeyException;
import java.security.cert.Certificate;
import java.security.spec.ECGenParameterSpec;
import java.util.Arrays;
import java.util.concurrent.Executor;
import java.util.function.Consumer;
import javax.crypto.AEADBadTagException;
import javax.crypto.KeyGenerator;

/**
 * The phone's three keys. All are made in Android's keystore and none can leave it: "who" says which phone this is,
 * "yes" signs once after each fingerprint or screen lock, "wrap" closes what the engine keeps on the disk. Everything
 * here may take its time: it is called on the shell's own thread, not on the main one.
 */
final class Keys {
    /** What came of it: the bytes, or null and why ("person", "gone", "fault"). Called once. */
    interface Given {
        void give(byte[] bytes, String why);
    }

    static final String WHO = "who";
    static final String YES = "yes";
    private static final String WRAP = "wrap";
    private static final String STORE = "AndroidKeyStore";

    /** What Android's keystore says of a key that the screen lock's end took along. */
    private static final String ENDED = "User changed or deleted their auth credentials";

    private final Context app;

    /** Whether the engine was told a key for a yes. */
    private boolean saidYes;

    Keys(Context app) {
        this.app = app;
    }

    /** The line shell_keys, with keys made where there are none; null when the keystore gives none. */
    byte[] line() {
        saidYes = false;
        byte[] who;
        try {
            who = spki(WHO);
        } catch (GeneralSecurityException | IOException | RuntimeException e) {
            Log.e("codearena", "the keystore gave no key", e);
            return null;
        }
        byte[] yes = null;
        if (locks()) {
            try {
                yes = spki(YES);
                saidYes = true;
            } catch (GeneralSecurityException | IOException | RuntimeException e) {
                Log.e("codearena", "the keystore gave no key for a yes", e);
            }
        }
        return Line.keys(who, yes);
    }

    /** The line again when the phone got a screen lock since, or lost it; else null. */
    byte[] news() {
        return locks() == saidYes ? null : line();
    }

    /** Whether the phone has a screen lock: without one no key can ask for the person. */
    boolean locks() {
        return app.getSystemService(KeyguardManager.class).isDeviceSecure();
    }

    /** A key that is gone is taken away, so that the next line() makes it anew. */
    void drop(String name) {
        try {
            store().deleteEntry(name);
        } catch (GeneralSecurityException | IOException | RuntimeException e) {
            Log.e("codearena", "a key could not be taken away", e);
        }
    }

    /** All of them are taken away, once everything that they closed or signed is. The next line() makes new ones. */
    void forget() {
        for (String each : new String[] {WHO, YES, WRAP}) drop(each);
    }

    void who(byte[] text, Given given) {
        byte[] signed;
        try {
            Signature signature = signature(WHO);
            signature.update(text);
            signed = signature.sign();
        } catch (GeneralSecurityException | IOException | RuntimeException e) {
            given.give(null, why(e));
            return;
        }
        given.give(signed, null);
    }

    /**
     * Asks for the fingerprint or the screen lock, and signs this one text after it. Only App.sign calls this, after
     * the rule (Shown.take). The key itself holds it too: without the person the keystore signs nothing. what: the
     * sheet's title, so that the person sees which question it is.
     */
    void yes(Activity screen, String what, byte[] text, CancellationSignal cancel, Executor own, Given given) {
        Signature signature;
        try {
            signature = signature(YES);
        } catch (GeneralSecurityException | IOException | RuntimeException e) {
            given.give(null, why(e));
            return;
        }
        BiometricPrompt.AuthenticationCallback asked =
                new BiometricPrompt.AuthenticationCallback() {
                    @Override
                    public void onAuthenticationSucceeded(BiometricPrompt.AuthenticationResult result) {
                        byte[] signed;
                        try {
                            Signature opened = result.getCryptoObject().getSignature();
                            opened.update(text);
                            signed = opened.sign();
                        } catch (GeneralSecurityException | RuntimeException e) {
                            given.give(null, why(e));
                            return;
                        }
                        given.give(signed, null);
                    }

                    /** The last word: put away, too many tries, taken back. A finger that did not fit is none. */
                    @Override
                    public void onAuthenticationError(int code, CharSequence words) {
                        given.give(null, "person");
                    }
                };
        screen.runOnUiThread(
                () -> {
                    if (cancel.isCanceled() || screen.isFinishing() || screen.isDestroyed()) {
                        given.give(null, "person");
                        return;
                    }
                    try {
                        new BiometricPrompt.Builder(screen)
                                .setTitle(screen.getString(R.string.allow_once))
                                .setSubtitle(what)
                                .setAllowedAuthenticators(
                                        BiometricManager.Authenticators.BIOMETRIC_STRONG
                                                | BiometricManager.Authenticators.DEVICE_CREDENTIAL)
                                .build()
                                .authenticate(new BiometricPrompt.CryptoObject(signature), cancel, own, asked);
                    } catch (RuntimeException e) {
                        // A phone that will not ask this way: the engine hears a no, and the app goes on.
                        Log.e("codearena", "the person could not be asked", e);
                        given.give(null, "fault");
                    }
                });
    }

    /** Asks for the finger or the screen lock to open the app. over: whether it was the person; called once. */
    void person(Activity screen, Consumer<Boolean> over) {
        BiometricPrompt.AuthenticationCallback asked =
                new BiometricPrompt.AuthenticationCallback() {
                    @Override
                    public void onAuthenticationSucceeded(BiometricPrompt.AuthenticationResult result) {
                        over.accept(true);
                    }

                    @Override
                    public void onAuthenticationError(int code, CharSequence words) {
                        over.accept(false);
                    }
                };
        try {
            new BiometricPrompt.Builder(screen)
                    .setTitle(screen.getString(R.string.locked))
                    .setAllowedAuthenticators(
                            BiometricManager.Authenticators.BIOMETRIC_STRONG
                                    | BiometricManager.Authenticators.DEVICE_CREDENTIAL)
                    .build()
                    .authenticate(new CancellationSignal(), screen.getMainExecutor(), asked);
        } catch (RuntimeException e) {
            Log.e("codearena", "the person could not be asked", e);
            over.accept(false);
        }
    }

    /** bytes closed, or opened. What is handed in is overwritten: when it is closed it was somebody's key. */
    void wrap(boolean open, byte[] bytes, Given given) {
        byte[] made;
        try {
            Key key = store().getKey(WRAP, null);
            if (key == null && open) {
                given.give(null, "gone");
                return;
            }
            if (key == null) key = makeWrap();
            made = open ? Closed.open(key, bytes) : Closed.close(key, bytes);
        } catch (AEADBadTagException e) {
            // Closed by a key that was here before this one.
            given.give(null, "gone");
            return;
        } catch (GeneralSecurityException | IOException | RuntimeException e) {
            given.give(null, why(e));
            return;
        } finally {
            Arrays.fill(bytes, (byte) 0);
        }
        given.give(made, null);
    }

    private static KeyStore store() throws GeneralSecurityException, IOException {
        KeyStore store = KeyStore.getInstance(STORE);
        store.load(null);
        return store;
    }

    private static Signature signature(String name) throws GeneralSecurityException, IOException {
        Key key = store().getKey(name, null);
        if (key == null) throw new KeyPermanentlyInvalidatedException("not there");
        Signature signature = Signature.getInstance("SHA256withECDSA");
        signature.initSign((PrivateKey) key);
        return signature;
    }

    /** "gone" only for a key that surely is: a fault that passes must not cost the person their pairing. */
    private static String why(Exception e) {
        for (Throwable t = e; t != null; t = t.getCause()) {
            if (t instanceof KeyPermanentlyInvalidatedException) return "gone";
            // Asked for by its name, an ended key shows itself otherwise: Android 11 to 16 hand on those words alone
            // and leave the fault they came with behind (AndroidKeyStoreSpi.engineGetKey).
            if (t instanceof UnrecoverableKeyException && t.getCause() == null && ENDED.equals(t.getMessage())) {
                return "gone";
            }
        }
        Log.e("codearena", "the keystore had a fault", e);
        return "fault";
    }

    /** A key's public half, SPKI in DER as the protocol wants it. */
    private byte[] spki(String name) throws GeneralSecurityException, IOException {
        Certificate there = store().getCertificate(name);
        if (there != null && !(name.equals(YES) && isGone(name))) return there.getPublicKey().getEncoded();
        try {
            if (hasChip()) return makePair(name, true);
        } catch (ProviderException e) {
            Log.w("codearena", "not in the chip", e);
        }
        return makePair(name, false);
    }

    /** Taking off the screen lock ends the key "yes" for ever, though its public half still lies there. */
    private static boolean isGone(String name) {
        try {
            signature(name);
            return false;
        } catch (GeneralSecurityException | IOException | RuntimeException e) {
            return why(e).equals("gone");
        }
    }

    private boolean hasChip() {
        return app.getPackageManager().hasSystemFeature(PackageManager.FEATURE_STRONGBOX_KEYSTORE);
    }

    private static byte[] makePair(String name, boolean chip) throws GeneralSecurityException {
        KeyGenParameterSpec.Builder spec =
                new KeyGenParameterSpec.Builder(name, KeyProperties.PURPOSE_SIGN)
                        .setAlgorithmParameterSpec(new ECGenParameterSpec("secp256r1"))
                        .setDigests(KeyProperties.DIGEST_SHA256)
                        .setIsStrongBoxBacked(chip);
        if (name.equals(YES)) {
            // 0: the person is asked for every single signature. A finger added later opens it as the lock does, which
            // whoever adds one must know: the key does not end by that, but with the screen lock.
            spec.setUserAuthenticationRequired(true)
                    .setUserAuthenticationParameters(
                            0, KeyProperties.AUTH_BIOMETRIC_STRONG | KeyProperties.AUTH_DEVICE_CREDENTIAL)
                    .setInvalidatedByBiometricEnrollment(false);
        }
        KeyPairGenerator maker = KeyPairGenerator.getInstance(KeyProperties.KEY_ALGORITHM_EC, STORE);
        maker.initialize(spec.build());
        return maker.generateKeyPair().getPublic().getEncoded();
    }

    private Key makeWrap() throws GeneralSecurityException {
        try {
            if (hasChip()) return makeWrap(true);
        } catch (ProviderException e) {
            Log.w("codearena", "not in the chip", e);
        }
        return makeWrap(false);
    }

    private static Key makeWrap(boolean chip) throws GeneralSecurityException {
        KeyGenerator maker = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, STORE);
        maker.init(
                new KeyGenParameterSpec.Builder(
                                WRAP, KeyProperties.PURPOSE_ENCRYPT | KeyProperties.PURPOSE_DECRYPT)
                        .setKeySize(256)
                        .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                        .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                        .setIsStrongBoxBacked(chip)
                        .build());
        return maker.generateKey();
    }
}
