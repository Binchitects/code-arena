package codearena.shell;

import android.content.pm.PackageManager;
import android.graphics.Typeface;
import android.text.InputType;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.widget.Button;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.TextView;
import org.json.JSONArray;
import org.json.JSONObject;

/**
 * The shell's own screens but for a question's (Sheet). Each is drawn whole from what App holds, and holds nothing. Here
 * are pairing's and the lock's; signing in is in Forms, the settings in Own.
 */
final class Front extends Parts {
    Front(Main screen, App app) {
        super(screen, app);
    }

    /** What stands over the page now, or null. */
    View draw() {
        switch (app.shown.what()) {
            case FORM:
                return form();
            case CAMERA:
                return camera();
            case SHEET:
                return sheet(app.sheet);
            case DIGITS:
                return digits(app.pairing);
            case ARENA:
                return new Forms(screen, app).draw();
            case SETTINGS:
                return new Own(screen, app).settings();
            case ABOUT:
                return new Own(screen, app).about();
            case LICENCES:
                return new Own(screen, app).licences();
            default:
                return null;
        }
    }

    /** While the app is locked: over everything, and nothing of what is under it. */
    View locked() {
        LinearLayout in = column();
        in.setGravity(Gravity.CENTER_VERTICAL);
        title(in, say(R.string.locked));
        text(in, say(R.string.locked_why));
        button(in, R.string.open, v -> app.unlock()).setId(R.id.unlock);
        return scrolls(in);
    }

    // ---- pairing ----

    private View form() {
        LinearLayout in = column();
        title(in, say(R.string.pair_title));
        text(in, say(R.string.pair_how));
        if (screen.getPackageManager().hasSystemFeature(PackageManager.FEATURE_CAMERA_ANY)) {
            button(in, R.string.pair_camera, v -> screen.camera());
        }
        // The code is a secret for two minutes: it is held by the field alone, as a password is.
        int type =
                InputType.TYPE_CLASS_TEXT
                        | InputType.TYPE_TEXT_FLAG_MULTI_LINE
                        | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS;
        EditText code = field(in, R.id.pair_code, R.string.pair_paste, "", type, null);
        code.setMaxLines(6);
        button(in, R.string.go_on, v -> app.code(code.getText().toString())).setId(R.id.pair_go);
        button(in, R.string.close, v -> app.back());
        return scrolls(in);
    }

    private View camera() {
        LinearLayout in = column();
        title(in, say(R.string.camera_title));
        Scan scan = new Scan(screen, app::scanned);
        in.addView(scan, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1));
        button(in, R.string.close, v -> app.back());
        return in;
    }

    /** Pairing's sheet: its words as the engine says them. */
    private View sheet(JSONObject m) {
        long number = m.optLong("sheet");
        LinearLayout in = column();
        title(in, Signs.seen(App.word(m, "title")));
        JSONArray rows = m.optJSONArray("rows");
        for (int i = 0; rows != null && i < rows.length(); i++) {
            JSONObject row = rows.optJSONObject(i);
            if (row == null) continue;
            if (!row.isNull("label")) whole(in, App.word(row, "label"), false).setTypeface(Typeface.DEFAULT_BOLD);
            whole(in, App.word(row, "text"), row.optBoolean("code"));
        }
        if (!m.isNull("warning")) whole(in, App.word(m, "warning"), false).setTypeface(Typeface.DEFAULT_BOLD);
        if (m.optBoolean("allow")) {
            Button allow =
                    button(
                            in,
                            R.string.pair,
                            v -> {
                                // Once: what comes of it is drawn anew.
                                v.setEnabled(false);
                                app.press(number, "allow");
                            });
            allow.setId(R.id.pair_allow);
            uncovered(allow);
        }
        button(in, R.string.not_now, v -> app.press(number, "deny"));
        if (!App.word(m, "text").isEmpty()) speaks(text(in, App.word(m, "text")));
        return scrolls(in);
    }

    private View digits(JSONObject m) {
        LinearLayout in = column();
        String state = App.word(m, "state");
        boolean failed = state.equals("failed");
        boolean over = App.pairingOver(state);
        int title = R.string.pair_dialling;
        if (state.equals("waits")) title = R.string.pair_waits;
        if (state.equals("paired")) title = R.string.pair_done;
        if (failed) title = R.string.pair_failed;
        speaks(title(in, say(title)));
        if (!App.word(m, "computer").isEmpty()) text(in, Signs.seen(App.word(m, "computer")));
        String six = App.word(m, "digits");
        if (!six.isEmpty() && !over) {
            TextView large = text(in, six);
            large.setId(R.id.pair_digits);
            large.setTextSize(48);
            large.setTypeface(Typeface.MONOSPACE);
            large.setGravity(Gravity.CENTER);
            large.setTextDirection(View.TEXT_DIRECTION_LTR);
            // Read out one by one: they are compared, not counted.
            large.setContentDescription(six.replace(" ", "").replaceAll("(?<=.)(?=.)", " "));
        }
        if (!App.word(m, "text").isEmpty()) speaks(text(in, App.word(m, "text")));
        if (failed) button(in, R.string.try_again, v -> app.go(Shown.What.FORM));
        button(in, over ? R.string.done : R.string.close, v -> app.back()).setId(R.id.pair_close);
        View all = scrolls(in);
        // The person looks from one screen to the other: this one does not go dark meanwhile.
        all.setKeepScreenOn(!over);
        return all;
    }
}
