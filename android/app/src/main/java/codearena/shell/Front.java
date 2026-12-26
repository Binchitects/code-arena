package codearena.shell;

import android.annotation.SuppressLint;
import android.content.Context;
import android.content.pm.PackageManager;
import android.content.res.TypedArray;
import android.graphics.Color;
import android.graphics.Typeface;
import android.text.InputType;
import android.view.Gravity;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.inputmethod.EditorInfo;
import android.widget.Button;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;
import android.widget.Toast;
import org.json.JSONArray;
import org.json.JSONObject;

/** The shell's own screens, in Android's plain views. Each is drawn whole from what App holds, and holds nothing. */
final class Front {
    private final Main screen;
    private final App app;

    Front(Main screen, App app) {
        this.screen = screen;
        this.app = app;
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
            default:
                return null;
        }
    }

    // ---- pairing ----

    private View form() {
        LinearLayout in = column();
        title(in, screen.getString(R.string.pair_title));
        text(in, screen.getString(R.string.pair_how));
        if (screen.getPackageManager().hasSystemFeature(PackageManager.FEATURE_CAMERA_ANY)) {
            button(in, R.string.pair_camera, v -> screen.camera());
        }
        TextView label = text(in, screen.getString(R.string.pair_paste));
        EditText code = new EditText(screen);
        code.setId(View.generateViewId());
        label.setLabelFor(code.getId());
        code.setInputType(
                InputType.TYPE_CLASS_TEXT
                        | InputType.TYPE_TEXT_FLAG_MULTI_LINE
                        | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
        // The code is a secret for two minutes: no keyboard learns it, and no box fills it in by itself.
        code.setImeOptions(EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING | EditorInfo.IME_FLAG_NO_EXTRACT_UI);
        code.setImportantForAutofill(View.IMPORTANT_FOR_AUTOFILL_NO);
        code.setMaxLines(6);
        in.addView(code);
        button(in, R.string.go_on, v -> app.code(code.getText().toString()));
        button(in, R.string.close, v -> app.back());
        return scrolls(in);
    }

    private View camera() {
        LinearLayout in = column();
        title(in, screen.getString(R.string.camera_title));
        Scan scan = new Scan(screen, app::scanned);
        in.addView(scan, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1));
        button(in, R.string.close, v -> app.back());
        return in;
    }

    /** Pairing's sheet: its words as the engine says them. */
    private View sheet(JSONObject m) {
        long number = m.optLong("sheet");
        LinearLayout in = column();
        title(in, App.word(m, "title"));
        JSONArray rows = m.optJSONArray("rows");
        for (int i = 0; rows != null && i < rows.length(); i++) {
            JSONObject row = rows.optJSONObject(i);
            if (row == null) continue;
            if (!row.isNull("label")) text(in, App.word(row, "label")).setTypeface(Typeface.DEFAULT_BOLD);
            TextView words = text(in, App.word(row, "text"));
            words.setTextIsSelectable(true);
            if (row.optBoolean("code")) words.setTypeface(Typeface.MONOSPACE);
        }
        if (!m.isNull("warning")) text(in, App.word(m, "warning")).setTypeface(Typeface.DEFAULT_BOLD);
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
        boolean over = failed || state.equals("paired");
        int title = R.string.pair_dialling;
        if (state.equals("waits")) title = R.string.pair_waits;
        if (state.equals("paired")) title = R.string.pair_done;
        if (failed) title = R.string.pair_failed;
        speaks(title(in, screen.getString(title)));
        if (!App.word(m, "computer").isEmpty()) text(in, App.word(m, "computer"));
        String six = App.word(m, "digits");
        if (!six.isEmpty() && !over) {
            TextView large = text(in, six);
            large.setTextSize(48);
            large.setTypeface(Typeface.MONOSPACE);
            large.setGravity(Gravity.CENTER);
            large.setTextDirection(View.TEXT_DIRECTION_LTR);
            // Read out one by one: they are compared, not counted.
            large.setContentDescription(six.replace(" ", "").replaceAll("(?<=.)(?=.)", " "));
        }
        if (!App.word(m, "text").isEmpty()) speaks(text(in, App.word(m, "text")));
        if (failed) button(in, R.string.try_again, v -> app.go(Shown.What.FORM));
        button(in, over ? R.string.done : R.string.close, v -> app.back());
        View all = scrolls(in);
        // The person looks from one screen to the other: this one does not go dark meanwhile.
        all.setKeepScreenOn(!over);
        return all;
    }

    // ---- the parts ----

    private int dp(int size) {
        return Math.round(size * screen.getResources().getDisplayMetrics().density);
    }

    private LinearLayout column() {
        LinearLayout in = new LinearLayout(screen);
        in.setOrientation(LinearLayout.VERTICAL);
        in.setPadding(dp(24), dp(24), dp(24), dp(24));
        in.setBackgroundColor(ground(screen));
        return in;
    }

    private View scrolls(LinearLayout in) {
        ScrollView all = new ScrollView(screen);
        all.setFillViewport(true);
        all.setBackgroundColor(ground(screen));
        all.addView(in);
        return all;
    }

    private static int ground(Context context) {
        TypedArray its = context.obtainStyledAttributes(new int[] {android.R.attr.colorBackground});
        int colour = its.getColor(0, Color.BLACK);
        its.recycle();
        return colour;
    }

    private TextView title(LinearLayout in, String words) {
        TextView view = text(in, words);
        view.setTextSize(22);
        view.setAccessibilityHeading(true);
        return view;
    }

    private TextView text(LinearLayout in, String words) {
        TextView view = new TextView(screen);
        view.setText(words);
        view.setTextSize(16);
        view.setTextDirection(View.TEXT_DIRECTION_FIRST_STRONG);
        view.setPadding(0, dp(6), 0, dp(6));
        in.addView(view);
        return view;
    }

    private Button button(LinearLayout in, int words, View.OnClickListener pressed) {
        Button view = new Button(screen);
        view.setText(words);
        view.setAllCaps(false);
        view.setMinHeight(dp(48));
        view.setOnClickListener(pressed);
        in.addView(view);
        return view;
    }

    private static void speaks(TextView view) {
        view.setAccessibilityLiveRegion(View.ACCESSIBILITY_LIVE_REGION_POLITE);
    }

    /** A press through another app's window over ours is none, and the person is told why nothing happens. */
    @SuppressLint("ClickableViewAccessibility") // It only refuses: a click of an accessibility service is no touch.
    private void uncovered(Button allow) {
        int covered = MotionEvent.FLAG_WINDOW_IS_OBSCURED | MotionEvent.FLAG_WINDOW_IS_PARTIALLY_OBSCURED;
        allow.setOnTouchListener(
                (view, touch) -> {
                    if ((touch.getFlags() & covered) == 0) return false;
                    if (touch.getActionMasked() == MotionEvent.ACTION_DOWN) {
                        Toast.makeText(screen, R.string.covered, Toast.LENGTH_LONG).show();
                    }
                    return true;
                });
    }
}
