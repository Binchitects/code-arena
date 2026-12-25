package codearena.shell;

/**
 * The app's engine, a Rust library (crates/ca-phone behind crates/ca-phone-jni). Text goes as bytes of UTF-8; the lines
 * are those of docs/phone-protocol.md ("Inside the app").
 *
 * The functions' names in the library hold this package and class: neither can be renamed. There is no Android in this
 * file, so that android/try/BridgeTry.java runs it on any Java machine.
 */
public final class Engine {
    static {
        System.loadLibrary("ca_phone_jni");
    }

    private Engine() {}

    /** What the engine calls, all of it on its own thread "phone-calls", one after the other. */
    public interface Calls {
        /** One line or more for the page, each with its line end. */
        void toPage(byte[] lines);

        /** One line for the shell. */
        void toShell(byte[] line);

        /** text signed by the keystore's key "who" or "yes"; the answer goes to give(ask, ...). */
        void sign(long ask, String key, long sheet, byte[] text);

        /** bytes closed by the keystore's own key, or opened; the answer goes to give(ask, ...). */
        void wrap(long ask, boolean open, byte[] bytes);
    }

    /** Starts the engine and comes back at once. Throws IllegalStateException with words when it cannot. */
    public static native void start(byte[] setup, Calls shell);

    /** One line of the page's. */
    public static native void page(byte[] line);

    /** One line of the shell's; secret: a password, a code or a key, or null. The caller overwrites it after. */
    public static native void shell(byte[] line, byte[] secret);

    /** The answer to a sign or a wrap; bytes null: a no, and why ("person", "gone", "fault"). */
    public static native void give(long ask, byte[] bytes, String why);

    public static native void stop();

    // The two for tests are in no library that is given out: calling one there throws UnsatisfiedLinkError.

    static native void panicForTest();

    static native void callsForTest();
}
