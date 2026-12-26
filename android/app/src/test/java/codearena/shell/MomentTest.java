package codearena.shell;

import static org.junit.Assert.assertEquals;

import org.junit.Test;

public class MomentTest {
    private static final long NOW = 5000;

    private final Moment moment = new Moment();

    @Test
    public void allowSleepsForAMomentFromTheDrawingThatHasIt() {
        assertEquals("not drawn", Moment.LONG, moment.left(NOW));
        moment.drawn(false, NOW);
        assertEquals("however long the question stood there", Moment.LONG, moment.left(NOW + 60_000));
        moment.drawn(true, NOW);
        assertEquals(Moment.LONG, moment.left(NOW));
        assertEquals(1, moment.left(NOW + Moment.LONG - 1));
        assertEquals(0, moment.left(NOW + Moment.LONG));
        assertEquals(0, moment.left(NOW + 60_000));
    }

    /** The end of the question comes in sight, the line under the buttons changes: the moment is the first drawing's. */
    @Test
    public void anotherDrawingDoesNotBeginItAnew() {
        moment.drawn(true, NOW);
        moment.drawn(true, NOW + Moment.LONG - 1);
        assertEquals(0, moment.left(NOW + Moment.LONG));
    }

    /** The answer was on its way and did not go: Allow stands there again, for a new press. */
    @Test
    public void allowThatComesBackSleepsOnceMore() {
        moment.drawn(true, NOW);
        moment.drawn(false, NOW + 1000);
        moment.drawn(true, NOW + 2000);
        assertEquals(Moment.LONG, moment.left(NOW + 2000));
    }
}
