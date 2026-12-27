package codearena.shell;

import android.view.View;
import android.widget.Button;
import android.widget.EditText;
import android.widget.LinearLayout;
import java.text.DateFormat;
import java.util.Date;
import org.json.JSONArray;
import org.json.JSONObject;

/**
 * A certificate for Arena: its text pasted, and the look at one before it counts. What stands in it is read out here to
 * be shown; whether it is good, and for whom, the engine says.
 */
final class Certs extends Parts {
    private static final long DAY = 24 * 60 * 60 * 1000L;

    /** With fewer days than this left it is said how many. */
    private static final int FEW = 30;

    Certs(Main screen, App app) {
        super(screen, app);
    }

    View paste() {
        LinearLayout in = body();
        EditText text = area(in, R.id.cert_text, R.string.cert_paste_label, 120);
        fault(in, text).says(app.way().refused);
        help(in, R.string.cert_paste_help);
        Button read = button(in, R.string.cert_read, Look.MAIN, v -> app.read(taken(text, true)));
        read.setId(R.id.cert_read);
        over(read, 24);
        return frame(bar(R.string.cert_paste_title, true), in, null);
    }

    /** One that was read, to be said yes or no to; or the facts of the one that is there already. */
    View look() {
        JSONObject m = app.looks;
        Cert cert = app.looked;
        boolean asks = m != null;
        boolean valid = !asks || App.word(m, "state").equals("look");
        LinearLayout in = body();
        if (asks) {
            title(in, say(R.string.cert_right));
            over(muted(in, say(R.string.cert_right_how), 14), 4);
        }
        facts(in, cert, valid);
        Foot foot = foot(true);
        if (!asks) {
            button(foot.buttons, R.string.close, Look.SECOND, v -> app.back());
            return frame(bar(R.string.cert, true), in, foot);
        }
        String text = App.word(m, "text");
        if (!valid) {
            fails(in, text);
            button(foot.buttons, R.string.cert_other, Look.SECOND, v -> app.another());
            return frame(bar(R.string.cert, true), in, foot);
        }
        // Not for both of Arena's names: it can be used all the same, and that is not the easy way.
        JSONArray names = m.optJSONArray("names");
        boolean lacks = names != null && names.length() < 2;
        if (lacks) {
            warns(in, text);
        } else if (!text.isEmpty()) {
            box(in, Icon.SHIELD, R.color.muted, R.color.line, text);
        }
        button(foot.buttons, R.string.cert_not, lacks ? Look.MAIN : Look.SECOND, v -> app.back());
        Button yes =
                button(
                        foot.buttons,
                        lacks ? R.string.cert_anyway : R.string.cert_yes,
                        lacks ? Look.SECOND : Look.MAIN,
                        v -> app.uses());
        yes.setId(R.id.cert_yes);
        uncovered(yes, foot);
        return frame(bar(R.string.cert, true), in, foot);
    }

    private void facts(LinearLayout in, Cert cert, boolean valid) {
        Cert.Facts read = cert.facts();
        LinearLayout card = card(in);
        if (!read.names.isEmpty()) {
            LinearLayout names = fact(card, R.string.cert_for);
            whole(names, String.join("\n", read.names), false);
            if (cert.ca) muted(names, say(R.string.cert_ca), 13);
        }
        if (!read.by.isEmpty()) {
            String by = read.by;
            if (read.itself) by = say(cert.ca ? R.string.cert_itself : R.string.cert_itself_own);
            whole(fact(card, R.string.cert_by), by, false);
        }
        String until = DateFormat.getDateInstance(DateFormat.LONG).format(new Date(cert.until));
        LinearLayout good = fact(card, R.string.cert_good_until);
        if (valid) {
            text(good, until);
        } else {
            words(good, until, 16, NORMAL, R.color.danger, 1.5f);
        }
        long days = (cert.until - System.currentTimeMillis()) / DAY;
        if (valid && days >= 0 && days < FEW) {
            int all = (int) days;
            muted(good, screen.getResources().getQuantityString(R.plurals.cert_days, all, all), 13);
        }
        number(fact(card, R.string.sha256), read.sha256);
    }
}
