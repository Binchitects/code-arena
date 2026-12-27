package codearena.shell;

import android.content.pm.PackageManager;
import android.graphics.Typeface;
import android.graphics.drawable.Drawable;
import android.graphics.drawable.GradientDrawable;
import android.graphics.drawable.InsetDrawable;
import android.graphics.drawable.LayerDrawable;
import android.text.SpannableString;
import android.text.Spanned;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.widget.Button;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;
import org.json.JSONArray;
import org.json.JSONObject;

/**
 * The shell's own screens but for a question's (Sheet). Each is drawn whole from what App holds, and holds nothing. Here
 * are pairing's and the lock's; signing in is in Forms, a certificate in Certs, the settings in Own.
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
            case PASTE:
                return new Certs(screen, app).paste();
            case CERT:
                return new Certs(screen, app).look();
            case SETTINGS:
                return new Own(screen, app).settings();
            case CONNECTION:
                return new Own(screen, app).connection();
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
        LinearLayout in = body();
        in.setGravity(Gravity.CENTER);
        mark(in, 96);
        large(in, say(R.string.locked), 22);
        middle(muted(in, say(R.string.locked_why), 16), 8);
        Button open = with(button(in, R.string.open, Look.MAIN, v -> app.unlock()), Icon.UNLOCK, Look.MAIN);
        open.setId(R.id.unlock);
        LinearLayout.LayoutParams at =
                new LinearLayout.LayoutParams(dp(240), ViewGroup.LayoutParams.WRAP_CONTENT);
        at.topMargin = dp(24);
        open.setLayoutParams(at);
        return frame(null, in, null, R.color.editor);
    }

    /** Words over a screen, with one button or two (Main.words, Main.sure). What takes away is in its colour. */
    View asked(String text, int no, int yes, Runnable done, Runnable closes) {
        LinearLayout in = column();
        in.setBackground(shape(R.color.raised, R.color.edge, 12));
        in.setPaddingRelative(dp(20), dp(20), dp(20), dp(12));
        text(in, text);
        Twins both = new Twins(screen, dp(8));
        in.addView(both);
        over(both, 20);
        if (no != 0) button(both, no, Look.SECOND, v -> closes.run());
        button(
                both,
                yes,
                no != 0 ? Look.BAD : Look.SECOND,
                v -> {
                    closes.run();
                    if (done != null) done.run();
                });
        ScrollView all = new ScrollView(screen);
        all.addView(in);
        return all;
    }

    // ---- pairing ----

    private View form() {
        LinearLayout in = body();
        if (app.noCamera) warns(in, say(R.string.no_camera));
        step(in, 1, R.string.pair_step_1, false);
        LinearLayout second = step(in, 2, R.string.pair_step_2, false);
        LinearLayout caps = caps(second);
        Drawable gear = new Icon(screen, Icon.GEAR, dp(16), colour(R.color.text));
        cap(caps, "").setCompoundDrawablesRelativeWithIntrinsicBounds(gear, null, null, null);
        LinearLayout.LayoutParams then = new LinearLayout.LayoutParams(dp(16), dp(16));
        then.setMarginEnd(dp(8));
        icon(caps, Icon.NEXT, 16, R.color.muted).setLayoutParams(then);
        cap(caps, say(R.string.pair_phones));
        LinearLayout third = step(in, 3, R.string.pair_step_3, true);
        cap(caps(third), say(R.string.pair_add));
        if (screen.getPackageManager().hasSystemFeature(PackageManager.FEATURE_CAMERA_ANY)) {
            Button read = button(in, R.string.pair_camera, Look.MAIN, v -> screen.camera());
            over(with(read, Icon.CAMERA, Look.MAIN), 20);
        }
        EditText code = area(in, R.id.pair_code, R.string.pair_paste, 48);
        code.setMaxLines(6);
        // The button beside it, so that the keyboard does not cover it.
        in.removeView(code);
        LinearLayout row = new LinearLayout(screen);
        row.setGravity(Gravity.BOTTOM);
        // Else the button is moved up to the field's line of text, and its upper edge is cut off.
        row.setBaselineAligned(false);
        in.addView(row);
        over(row, 6);
        row.addView(code, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1));
        Button go = button(row, R.string.go_on, Look.SECOND, v -> app.code(code.getText().toString()));
        go.setId(R.id.pair_go);
        LinearLayout.LayoutParams at =
                new LinearLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        at.setMarginStart(dp(8));
        go.setLayoutParams(at);
        help(in, R.string.pair_paste_help);
        note(in, say(R.string.pair_network));
        return frame(bar(R.string.pair_title, false), in, null);
    }

    /** One of the steps on the computer: its number, the line that leads to the next, and the room for its keys. */
    private LinearLayout step(LinearLayout in, int number, int words, boolean last) {
        LinearLayout all = new LinearLayout(screen);
        in.addView(all);
        LinearLayout side = column();
        side.setGravity(Gravity.CENTER_HORIZONTAL);
        LinearLayout.LayoutParams wide = new LinearLayout.LayoutParams(dp(28), ViewGroup.LayoutParams.MATCH_PARENT);
        wide.setMarginEnd(dp(12));
        all.addView(side, wide);
        TextView circle = words(side, String.valueOf(number), 13, BOLD, R.color.text, 1.2f);
        circle.setGravity(Gravity.CENTER);
        circle.setTextAlignment(View.TEXT_ALIGNMENT_GRAVITY);
        circle.setBackground(shape(R.color.button2, R.color.edge, 14));
        circle.setLayoutParams(new LinearLayout.LayoutParams(dp(28), dp(28)));
        if (!last) {
            View line = new View(screen);
            line.setBackgroundColor(colour(R.color.line));
            LinearLayout.LayoutParams at = new LinearLayout.LayoutParams(dp(1), 0, 1);
            at.topMargin = dp(4);
            at.bottomMargin = dp(4);
            side.addView(line, at);
        }
        LinearLayout says = column();
        says.setPadding(0, 0, 0, last ? 0 : dp(16));
        all.addView(says, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1));
        text(says, say(words));
        return says;
    }

    /** The keys a step names, as they look on the computer: a reader of the screen has their names in the words. */
    private LinearLayout caps(LinearLayout in) {
        LinearLayout row = new LinearLayout(screen);
        row.setGravity(Gravity.CENTER_VERTICAL);
        row.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS);
        in.addView(row);
        over(row, 6);
        return row;
    }

    private TextView cap(LinearLayout in, String words) {
        TextView view = words(in, words, 13, NORMAL, R.color.text, 1.35f);
        view.setBackground(shape(R.color.button2, R.color.edge, 4));
        view.setPaddingRelative(dp(8), dp(4), dp(8), dp(4));
        view.setMinHeight(dp(28));
        view.setGravity(Gravity.CENTER);
        LinearLayout.LayoutParams at =
                new LinearLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        at.setMarginEnd(dp(8));
        view.setLayoutParams(at);
        return view;
    }

    private View camera() {
        LinearLayout all = column();
        all.setBackgroundColor(colour(R.color.panel));
        all.addView(bar(R.string.camera_title, true));
        Corners corners = new Corners(screen, dp(268), dp(5), dp(12), colour(R.color.accent));
        all.addView(layers(new Scan(screen, app::scanned), corners), rest());
        Foot foot = foot(false);
        foot.line.setTextSize(14);
        foot.line.setLineHeight(Math.round(foot.line.getTextSize() * 1.45f));
        foot.says(say(R.string.camera_how));
        button(foot.buttons, R.string.camera_paste, Look.SECOND, v -> app.back());
        all.addView(foot.all);
        return all;
    }

    /** Pairing's sheet: its words as the engine says them. */
    private View sheet(JSONObject m) {
        long number = m.optLong("sheet");
        LinearLayout in = body();
        in.setGravity(Gravity.CENTER);
        LinearLayout both = new LinearLayout(screen);
        both.setGravity(Gravity.CENTER);
        in.addView(both);
        tile(both, Icon.PHONE);
        icon(both, Icon.SWAP, 24, R.color.muted);
        tile(both, Icon.COMPUTER);
        middle(title(in, Signs.seen(App.word(m, "title"))), 24);
        JSONArray rows = m.optJSONArray("rows");
        for (int i = 0; rows != null && i < rows.length(); i++) {
            JSONObject row = rows.optJSONObject(i);
            if (row == null) continue;
            if (!row.isNull("label")) middle(muted(in, Signs.seen(App.word(row, "label")), 13), 16);
            boolean code = row.optBoolean("code");
            TextView words = whole(muted(in, Signs.seen(App.word(row, "text")), 16), code);
            middle(words, 8);
        }
        if (!m.isNull("warning")) whole(warns(in, Signs.seen(App.word(m, "warning"))), false);
        Foot foot = foot(true);
        foot.says(App.word(m, "text"));
        button(foot.buttons, R.string.not_now, Look.SECOND, v -> app.press(number, "deny"));
        if (m.optBoolean("allow")) {
            Button allow =
                    button(
                            foot.buttons,
                            R.string.pair,
                            Look.MAIN,
                            v -> {
                                // Once: what comes of it is drawn anew.
                                v.setEnabled(false);
                                app.press(number, "allow");
                            });
            allow.setId(R.id.pair_allow);
            uncovered(allow, foot);
        }
        return frame(bar(R.string.pair_title, true), in, foot);
    }

    private void tile(LinearLayout in, String sign) {
        View view = icon(in, sign, 28, R.color.text);
        view.setBackground(shape(R.color.raised, R.color.edge, 10));
        LinearLayout.LayoutParams at = new LinearLayout.LayoutParams(dp(64), dp(64));
        at.setMargins(dp(16), 0, dp(16), 0);
        view.setLayoutParams(at);
    }

    private View digits(JSONObject m) {
        String state = App.word(m, "state");
        String computer = Signs.seen(App.word(m, "computer"));
        boolean failed = state.equals("failed");
        boolean over = App.pairingOver(state);
        LinearLayout in = body();
        in.setGravity(Gravity.CENTER);
        Foot foot = foot(false);
        if (over) {
            ended(in, failed ? Icon.ERROR : Icon.CHECK, failed ? R.color.danger : R.color.ok);
            speaks(large(in, say(failed ? R.string.pair_failed : R.string.pair_done), 22));
            if (!App.word(m, "text").isEmpty()) middle(speaks(text(in, App.word(m, "text"))), 8);
            Look second = failed ? Look.SECOND : Look.MAIN;
            button(foot.buttons, R.string.done, second, v -> app.back()).setId(R.id.pair_close);
            if (failed) button(foot.buttons, R.string.try_again, Look.MAIN, v -> app.go(Shown.What.FORM));
            return frame(null, in, foot, R.color.editor);
        }
        boolean waits = state.equals("waits");
        if (!waits) over(ring(in, 28), 0);
        middle(speaks(title(in, say(waits ? R.string.pair_waits : R.string.pair_dialling))), 16);
        if (!computer.isEmpty()) middle(muted(in, computer, 16), 4);
        String six = App.word(m, "digits");
        if (!six.isEmpty()) six(in, six);
        if (!App.word(m, "text").isEmpty()) middle(speaks(text(in, App.word(m, "text"))), 20);
        if (waits && !six.isEmpty()) {
            LinearLayout row = new LinearLayout(screen);
            row.setGravity(Gravity.CENTER);
            in.addView(row);
            over(row, 16);
            ring(row, 20);
            TextView words = muted(row, screen.getString(R.string.pair_waiting, computer), 14);
            LinearLayout.LayoutParams at =
                    new LinearLayout.LayoutParams(
                            ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
            at.setMarginStart(dp(10));
            words.setLayoutParams(at);
            box(in, Icon.CLOSE, R.color.danger, R.color.line, say(R.string.pair_not_same));
        }
        button(foot.buttons, R.string.close, Look.SECOND, v -> app.back()).setId(R.id.pair_close);
        View all = frame(bar(R.string.pair_title, true), in, foot);
        // The person looks from one screen to the other: this one does not go dark meanwhile.
        all.setKeepScreenOn(true);
        return all;
    }

    /** The digits as the engine sent them, in one text, each drawn on a key's cap as wide as the screen has room for. */
    private void six(LinearLayout in, String six) {
        TextView view = words(in, "", 34, MEDIUM, R.color.text, 1.2f);
        view.setId(R.id.pair_digits);
        view.setTypeface(Typeface.MONOSPACE);
        view.setTextDirection(View.TEXT_DIRECTION_LTR);
        view.setLineSpacing(0, 1);
        view.setMaxLines(1);
        middle(view, 20);
        int gap = dp(3);
        int blank = dp(10);
        int signs = six.replace(" ", "").length();
        int room = dp(Math.min(now().screenWidthDp, 640) - 32) - (six.length() - signs) * (blank + 2 * gap);
        int wide = Math.min(dp(48), room / Math.max(1, signs) - 2 * gap);
        // Large letters grow with the person's own size, as far as a cap holds them.
        float letter = Math.min(view.getTextSize(), wide * 1.2f);
        view.setTextSize(TypedValue.COMPLEX_UNIT_PX, letter);
        int high = Math.max(dp(64), Math.round(letter * 1.5f));
        SpannableString all = new SpannableString(six);
        for (int i = 0; i < six.length(); i++) {
            Cap cap = six.charAt(i) == ' ' ? new Cap(null, blank, high, gap) : new Cap(key(), wide, high, gap);
            all.setSpan(cap, i, i + 1, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
        }
        view.setText(all, TextView.BufferType.SPANNABLE);
        // Read out one by one: they are compared, not counted.
        view.setContentDescription(six.replace(" ", "").replaceAll("(?<=.)(?=.)", " "));
    }

    /** A key's cap, with the thicker edge under it. */
    private Drawable key() {
        GradientDrawable edge = shape(R.color.edge, 0, 4);
        GradientDrawable face = shape(R.color.button2, 0, 3);
        return new LayerDrawable(new Drawable[] {edge, new InsetDrawable(face, dp(1), dp(1), dp(1), dp(3))});
    }
}
