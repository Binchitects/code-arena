package codearena.shell;

/** How far the answer to a question is (show_sheet's state), and what can be pressed then. No Android in it. */
enum Answer {
    OPEN(true, true, false),
    /** The person is asked for the finger or the screen lock. */
    SIGNING(false, true, false),
    SENT(false, false, false),
    TAKEN(false, false, true),
    NOT_SENT(true, true, false),
    ELSEWHERE(false, false, true);

    final boolean allow;
    final boolean deny;

    /** The question is settled: nothing is left to press but Close. */
    final boolean over;

    Answer(boolean allow, boolean deny, boolean over) {
        this.allow = allow;
        this.deny = deny;
        this.over = over;
    }

    /** Whether Allow stands there. While an answer is on its way it does, asleep: no button moves under a finger. */
    boolean hasAllow(boolean may) {
        return !over && (may || !allow);
    }

    static Answer of(String state) {
        switch (state) {
            case "":
            case "open":
                return OPEN;
            case "signing":
                return SIGNING;
            case "taken":
                return TAKEN;
            case "not_sent":
                return NOT_SENT;
            case "elsewhere":
                return ELSEWHERE;
            default:
                // "sent", and one this shell does not know: nothing can be allowed in it.
                return SENT;
        }
    }
}
