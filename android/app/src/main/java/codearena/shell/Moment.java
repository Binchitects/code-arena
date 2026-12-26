package codearena.shell;

/**
 * The shell's own moment before Allow can be pressed, counted from the drawing in which it can be given for the first
 * time: a finger that was on its way to what stood there before allows nothing. A drawing nobody sees, as the app is
 * behind another, is none. No Android in it: the time is handed in.
 */
final class Moment {
    static final long LONG = 600;

    private static final long NOT_YET = -1;

    private long since = NOT_YET;

    /** Drawn at now; may: Allow can be given in this drawing. One in which it cannot begins the moment anew. */
    void drawn(boolean may, long now) {
        if (!may) {
            since = NOT_YET;
        } else if (since == NOT_YET) {
            since = now;
        }
    }

    /** How long Allow still sleeps, or 0. Before a drawing with it: the whole moment. */
    long left(long now) {
        return since == NOT_YET ? LONG : Math.max(0, since + LONG - now);
    }
}
