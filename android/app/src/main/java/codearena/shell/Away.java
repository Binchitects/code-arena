package codearena.shell;

/**
 * Whether the app is locked: after five minutes away, and at a start of the app when there is something to guard. No
 * Android in it: the time is handed in, by a clock that goes on while the phone sleeps. Asked from the engine's thread
 * too.
 */
final class Away {
    static final long MOST = 5 * 60 * 1000;

    private static final long HERE = -1;

    private boolean locked;

    /** Since when the app is behind. */
    private long since = HERE;

    /** locked: how long the app was away before this start nobody knows. */
    Away(boolean locked) {
        this.locked = locked;
    }

    synchronized boolean locked() {
        return locked;
    }

    /** The app went behind. */
    synchronized void leaves(long now) {
        if (since == HERE) since = now;
    }

    /** The app is in front again; secure: the phone has a screen lock. Without one nobody could open the app. */
    synchronized void returns(long now, boolean secure) {
        if (since != HERE && now - since >= MOST) locked = true;
        if (!secure) locked = false;
        since = HERE;
    }

    /** The person showed that it is them; whether the app was locked. */
    synchronized boolean opens() {
        boolean was = locked;
        locked = false;
        return was;
    }
}
