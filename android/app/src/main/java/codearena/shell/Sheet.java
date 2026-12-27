package codearena.shell;

import android.os.SystemClock;
import android.view.View;
import android.view.ViewGroup;
import android.widget.Button;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;
import org.json.JSONArray;
import org.json.JSONObject;

/**
 * A question's sheet: all of what the engine says of it, to be scrolled through, and under it Deny and Allow once, which
 * wakes when the end was in sight and it stood there for a moment (Moment). The view stays while the same question is
 * asked, so that the person keeps their place: another state changes the buttons and the line over them alone.
 */
final class Sheet extends Parts {
    private final long number;
    private final String words;
    private final View all;
    private final ScrollView scroll;
    private final Foot foot;
    private final Button close;
    private final Button deny;
    private final Button allow;

    private JSONObject said = new JSONObject();

    /** The end of the question was in sight once. */
    private boolean read;

    private final Moment moment = new Moment();
    private final Runnable wakes = this::buttons;

    /** was: the sheet before this one, when the phone was turned or its look changed; else null. */
    Sheet(Main screen, App app, Sheet was) {
        super(screen, app);
        JSONObject m = app.sheet;
        number = m.optLong("sheet");
        words = words(m);
        // What was read stays read. The moment before Allow begins anew: its place is another one.
        read = was != null && was.isOf(m) && was.read;

        LinearLayout in = body();
        LinearLayout name = new LinearLayout(screen);
        in.addView(name);
        ImageView asks = icon(name, Icon.QUESTION, 22, R.color.warn);
        LinearLayout.LayoutParams beside = new LinearLayout.LayoutParams(dp(22), dp(26));
        beside.setMarginEnd(dp(12));
        asks.setLayoutParams(beside);
        // The engine's own words: which command runs where is read here, sign by sign.
        TextView title = words(name, Signs.seen(App.word(m, "title")), 20, BOLD, R.color.text, 1.3f);
        title.setAccessibilityHeading(true);
        whole(title, false).setLayoutParams(new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1));
        JSONArray rows = m.optJSONArray("rows");
        for (int i = 0; rows != null && i < rows.length(); i++) {
            JSONObject row = rows.optJSONObject(i);
            if (row == null) continue;
            if (!row.isNull("label")) {
                over(whole(muted(in, Signs.seen(App.word(row, "label")), 13), false), 16);
            }
            boolean code = row.optBoolean("code");
            String text = App.word(row, "text");
            over(code ? code(in, text, 14) : whole(in, text, false), code ? 6 : 2);
        }
        if (!App.word(m, "warning").isEmpty()) whole(warns(in, Signs.seen(App.word(m, "warning"))), false);

        foot = foot(true);
        close = answer(R.string.close, Look.SECOND, "close");
        deny = answer(R.string.deny, Look.SECOND, "deny");
        allow = answer(R.string.allow_once, Look.MAIN, "allow");
        allow.setId(R.id.ask_allow);
        uncovered(allow, foot);

        all = frame(bar(say(R.string.question), true, () -> app.press(number, "close")), in, foot);
        scroll = all.findViewById(R.id.scroll);
        // Always in sight: it says that there is more, and where the end is.
        scroll.setScrollbarFadingEnabled(false);
        scroll.setVerticalScrollbarThumbDrawable(shape(R.color.edge, 0, 2));
        scroll.setOnScrollChangeListener((view, x, y, fromX, fromY) -> look());
        // Its height is known once it is laid out, and is another after the phone was turned.
        scroll.addOnLayoutChangeListener(
                (view, left, top, right, bottom, a, b, c, d) -> view.post(this::look));
    }

    private Button answer(int words, Look look, String press) {
        return button(
                foot.buttons,
                words,
                look,
                v -> {
                    // Once: the engine says what comes of it, and the buttons stand anew.
                    v.setEnabled(false);
                    app.press(number, press);
                });
    }

    /** Whether this is the sheet of what is asked now. */
    boolean isOf(JSONObject m) {
        return m.optLong("sheet") == number && words(m).equals(words);
    }

    /** What a sheet asks: for as long as these stay, it is the same question (Shown.sheet). */
    static String words(JSONObject m) {
        return App.word(m, "title") + "\n" + App.word(m, "warning") + "\n" + m.opt("rows");
    }

    /** How far the answer is, by the state the engine says. */
    View draw(JSONObject m) {
        said = m;
        buttons();
        return all;
    }

    private void look() {
        int high = scroll.getChildAt(0).getHeight();
        if (read || !Signs.atEnd(scroll.getScrollY(), scroll.getHeight(), high, dp(8))) return;
        read = true;
        buttons();
    }

    private void buttons() {
        Answer at = Answer.of(App.word(said, "state"));
        boolean may = said.optBoolean("allow");
        long now = SystemClock.uptimeMillis();
        // Behind another app nobody sees it: the moment begins when the app is in front again (App.front).
        boolean seen = may && at.allow && app.isFront();
        moment.drawn(seen, now);
        long left = moment.left(now);
        all.removeCallbacks(wakes);
        if (seen && left > 0) all.postDelayed(wakes, left);
        // Its place is kept while it is not there yet: Deny does not move under a finger when it comes.
        allow.setVisibility(at.hasAllow(may) ? View.VISIBLE : at.over ? View.GONE : View.INVISIBLE);
        boolean ready = may && at.allow && read && left == 0;
        allow.setEnabled(ready);
        deny.setVisibility(at.over ? View.GONE : View.VISIBLE);
        deny.setEnabled(at.deny);
        close.setVisibility(at.over ? View.VISIBLE : View.GONE);
        close.setEnabled(true);
        String text = App.word(said, "text");
        if (text.isEmpty()) text = words(at);
        if (may && at.allow && !read) text = (text + "\n" + say(R.string.read_first)).trim();
        if (ready && text.isEmpty()) text = say(R.string.lock_next);
        foot.says(text);
    }

    /** What is said of a state when the engine says no words with it. */
    private String words(Answer at) {
        switch (at) {
            case SENT:
                return say(R.string.sheet_sent);
            case TAKEN:
                return say(R.string.sheet_taken);
            case NOT_SENT:
                return say(R.string.sheet_not_sent);
            case ELSEWHERE:
                return say(R.string.sheet_elsewhere);
            default:
                return "";
        }
    }
}
