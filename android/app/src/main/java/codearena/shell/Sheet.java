package codearena.shell;

import android.graphics.Typeface;
import android.os.SystemClock;
import android.view.View;
import android.view.ViewGroup;
import android.widget.Button;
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
    private final LinearLayout all;
    private final ScrollView scroll;
    private final TextView stands;
    private final Button close;
    private final Button deny;
    private final Button allow;

    private JSONObject said = new JSONObject();

    /** The end of the question was in sight once. */
    private boolean read;

    private final Moment moment = new Moment();
    private final Runnable wakes = this::buttons;

    Sheet(Main screen, App app) {
        super(screen, app);
        JSONObject m = app.sheet;
        number = m.optLong("sheet");
        words = words(m);

        LinearLayout in = column();
        whole(in, App.word(m, "title"), false).setTextSize(22);
        JSONArray rows = m.optJSONArray("rows");
        for (int i = 0; rows != null && i < rows.length(); i++) {
            JSONObject row = rows.optJSONObject(i);
            if (row == null) continue;
            if (!row.isNull("label")) whole(in, App.word(row, "label"), false).setTypeface(Typeface.DEFAULT_BOLD);
            whole(in, App.word(row, "text"), row.optBoolean("code"));
        }
        if (!App.word(m, "warning").isEmpty()) {
            whole(in, App.word(m, "warning"), false).setTypeface(Typeface.DEFAULT_BOLD);
        }
        scroll = scrolls(in);
        scroll.setOnScrollChangeListener((view, x, y, fromX, fromY) -> look());
        // Its height is known once it is laid out, and is another after the phone was turned.
        scroll.addOnLayoutChangeListener(
                (view, left, top, right, bottom, a, b, c, d) -> view.post(this::look));

        LinearLayout foot = column();
        foot.setPadding(dp(16), dp(8), dp(16), dp(8));
        stands = text(foot, "");
        speaks(stands);
        LinearLayout row = new LinearLayout(screen);
        foot.addView(row);
        close = beside(row, R.string.close, "close");
        deny = beside(row, R.string.deny, "deny");
        allow = beside(row, R.string.allow_once, "allow");
        allow.setId(R.id.ask_allow);
        uncovered(allow);

        all = new LinearLayout(screen);
        all.setOrientation(LinearLayout.VERTICAL);
        all.setBackgroundColor(ground(screen));
        all.addView(scroll, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1));
        all.addView(foot);
    }

    private Button beside(LinearLayout row, int words, String press) {
        Button view =
                button(
                        row,
                        words,
                        v -> {
                            // Once: the engine says what comes of it, and the buttons stand anew.
                            v.setEnabled(false);
                            app.press(number, press);
                        });
        view.setLayoutParams(new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1));
        return view;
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
        allow.setEnabled(may && at.allow && read && left == 0);
        deny.setVisibility(at.over ? View.GONE : View.VISIBLE);
        deny.setEnabled(at.deny);
        close.setEnabled(true);
        String text = App.word(said, "text");
        if (text.isEmpty()) text = words(at);
        if (may && at.allow && !read) text = (text + "\n" + say(R.string.read_first)).trim();
        stands.setText(text);
        stands.setVisibility(text.isEmpty() ? View.GONE : View.VISIBLE);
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
