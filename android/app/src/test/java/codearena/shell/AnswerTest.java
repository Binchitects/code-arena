package codearena.shell;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

import org.junit.Test;

public class AnswerTest {
    @Test
    public void onlyAnOpenQuestionCanBeAllowed() {
        for (String state : new String[] {"", "open", "not_sent"}) assertTrue(state, Answer.of(state).allow);
        String[] others = {"signing", "sent", "taken", "elsewhere", "something new"};
        for (String state : others) assertFalse(state, Answer.of(state).allow);
    }

    /** While the finger is asked for the person may still say no. */
    @Test
    public void aNoIsThereUntilTheAnswerWent() {
        assertTrue(Answer.of("signing").deny);
        assertFalse(Answer.of("sent").deny);
        assertFalse(Answer.of("taken").deny);
    }

    /** "Sent" is not "taken": the sheet does not look as if it had worked. */
    @Test
    public void onlyWhatIsTakenOrAnsweredElsewhereIsOver() {
        for (Answer each : Answer.values()) {
            assertEquals(each.name(), each == Answer.TAKEN || each == Answer.ELSEWHERE, each.over);
        }
        assertEquals(Answer.SENT, Answer.of("sent"));
    }
}
