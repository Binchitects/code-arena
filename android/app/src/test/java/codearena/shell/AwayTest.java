package codearena.shell;

import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

import org.junit.Test;

public class AwayTest {
    private static final long LEFT = 1000;

    @Test
    public void fiveMinutesAwayLockTheApp() {
        Away away = new Away(false);
        away.leaves(LEFT);
        away.returns(LEFT + Away.MOST - 1, true);
        assertFalse(away.locked());
        away.leaves(LEFT);
        away.returns(LEFT + Away.MOST, true);
        assertTrue(away.locked());
        assertTrue(away.opens());
        assertFalse(away.locked());
        assertFalse("it was open", away.opens());
    }

    /** Opened, looked at the lock and left again: that opens nothing. */
    @Test
    public void aLockedAppStaysLocked() {
        Away away = new Away(true);
        away.returns(LEFT, true);
        assertTrue(away.locked());
        away.leaves(LEFT);
        away.returns(LEFT + 1, true);
        assertTrue(away.locked());
    }

    @Test
    public void inFrontNoTimeCounts() {
        Away away = new Away(false);
        away.returns(LEFT, true);
        away.returns(LEFT + 10 * Away.MOST, true);
        assertFalse(away.locked());
        // Told twice that it is behind, it is away since the first.
        away.leaves(LEFT);
        away.leaves(LEFT + Away.MOST - 1);
        away.returns(LEFT + Away.MOST, true);
        assertTrue(away.locked());
    }

    /** The person took the screen lock off: nobody could open the app any more. */
    @Test
    public void withoutAScreenLockThereIsNone() {
        Away away = new Away(true);
        away.returns(LEFT, false);
        assertFalse(away.locked());
    }
}
