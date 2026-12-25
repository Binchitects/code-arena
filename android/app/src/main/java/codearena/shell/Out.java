package codearena.shell;

import java.util.Arrays;
import java.util.concurrent.Executor;
import java.util.function.Supplier;

/**
 * The shell's lines on their way to the engine, one after the other on a thread of their own. The keystore may take
 * seconds to make a key and the screen waits for nothing, yet the engine must hear shell_keys before any other line:
 * so the keys are made on that thread too, and what is said meanwhile comes after them.
 */
final class Out {
    interface To {
        void shell(byte[] line, byte[] secret);
    }

    private final Executor own;
    private final To to;

    Out(Executor own, To to) {
        this.own = own;
        this.to = to;
    }

    /** After each start of the engine's: keys gives the line shell_keys, or null when the keystore gave none. */
    void begin(Supplier<byte[]> keys) {
        own.execute(
                () -> {
                    byte[] line = keys.get();
                    if (line != null) to.shell(line, null);
                });
    }

    /** One line; secret: a password, a code or a key, or null. It is overwritten once the engine has it. */
    void say(byte[] line, byte[] secret) {
        own.execute(
                () -> {
                    try {
                        to.shell(line, secret);
                    } finally {
                        if (secret != null) Arrays.fill(secret, (byte) 0);
                    }
                });
    }
}
