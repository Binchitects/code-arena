package codearena.shell;

import android.annotation.SuppressLint;
import android.content.Context;
import android.content.res.TypedArray;
import android.graphics.Color;
import android.graphics.Typeface;
import android.graphics.text.LineBreaker;
import android.text.Editable;
import android.text.InputType;
import android.text.Layout;
import android.text.TextWatcher;
import android.view.MotionEvent;
import android.view.View;
import android.view.inputmethod.EditorInfo;
import android.widget.Button;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;
import android.widget.Toast;
import java.util.function.Consumer;

/** What the shell's own screens are made of, in Android's plain views. */
abstract class Parts {
    final Main screen;
    final App app;

    Parts(Main screen, App app) {
        this.screen = screen;
        this.app = app;
    }

    final int dp(int size) {
        return Math.round(size * screen.getResources().getDisplayMetrics().density);
    }

    final String say(int words) {
        return screen.getString(words);
    }

    final LinearLayout column() {
        LinearLayout in = new LinearLayout(screen);
        in.setOrientation(LinearLayout.VERTICAL);
        in.setPadding(dp(24), dp(24), dp(24), dp(24));
        in.setBackgroundColor(ground(screen));
        return in;
    }

    final ScrollView scrolls(LinearLayout in) {
        ScrollView all = new ScrollView(screen);
        all.setFillViewport(true);
        all.setBackgroundColor(ground(screen));
        all.addView(in);
        return all;
    }

    static int ground(Context context) {
        TypedArray its = context.obtainStyledAttributes(new int[] {android.R.attr.colorBackground});
        int colour = its.getColor(0, Color.BLACK);
        its.recycle();
        return colour;
    }

    final TextView title(LinearLayout in, String words) {
        TextView view = text(in, words);
        view.setTextSize(22);
        view.setAccessibilityHeading(true);
        return view;
    }

    /** Over a part of a screen. */
    final TextView heading(LinearLayout in, int words) {
        TextView view = text(in, say(words));
        view.setTextSize(18);
        view.setTypeface(Typeface.DEFAULT_BOLD);
        view.setPadding(0, dp(24), 0, dp(6));
        view.setAccessibilityHeading(true);
        return view;
    }

    final TextView text(LinearLayout in, String words) {
        TextView view = new TextView(screen);
        view.setText(words);
        view.setTextSize(16);
        view.setTextDirection(View.TEXT_DIRECTION_FIRST_STRONG);
        view.setPadding(0, dp(6), 0, dp(6));
        in.addView(view);
        return view;
    }

    /** Words the person decides by: every sign of them, none added at a line's end, and those that hide are named. */
    final TextView whole(LinearLayout in, String words, boolean code) {
        TextView view = text(in, Signs.seen(words));
        view.setHyphenationFrequency(Layout.HYPHENATION_FREQUENCY_NONE);
        view.setBreakStrategy(LineBreaker.BREAK_STRATEGY_SIMPLE);
        view.setTextIsSelectable(true);
        if (code) {
            view.setTypeface(Typeface.MONOSPACE);
            view.setTextDirection(View.TEXT_DIRECTION_LTR);
        }
        return view;
    }

    final Button button(LinearLayout in, int words, View.OnClickListener pressed) {
        Button view = new Button(screen);
        view.setText(words);
        view.setAllCaps(false);
        view.setMinHeight(dp(48));
        view.setOnClickListener(pressed);
        in.addView(view);
        return view;
    }

    static void speaks(TextView view) {
        view.setAccessibilityLiveRegion(View.ACCESSIBILITY_LIVE_REGION_POLITE);
    }

    /**
     * A field and its label. No keyboard learns what is typed, no box fills it in by itself, and it is not among what
     * Android keeps of a screen it puts away. typed: hears each change, or null.
     */
    final EditText field(LinearLayout in, int id, int label, String value, int type, Consumer<String> typed) {
        text(in, say(label)).setLabelFor(id);
        EditText field = new EditText(screen);
        field.setId(id);
        field.setSaveEnabled(false);
        field.setInputType(type);
        field.setText(value);
        field.setImeOptions(EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING | EditorInfo.IME_FLAG_NO_EXTRACT_UI);
        field.setImportantForAutofill(View.IMPORTANT_FOR_AUTOFILL_NO);
        if (typed != null) {
            field.addTextChangedListener(
                    new TextWatcher() {
                        @Override
                        public void beforeTextChanged(CharSequence all, int start, int count, int after) {}

                        @Override
                        public void onTextChanged(CharSequence all, int start, int before, int count) {}

                        @Override
                        public void afterTextChanged(Editable all) {
                            typed.accept(all.toString());
                        }
                    });
        }
        in.addView(field);
        return field;
    }

    /** A field for a password or a key: its signs are not shown, and nobody holds them but the field. */
    final EditText secret(LinearLayout in, int id, int label) {
        return field(in, id, label, "", InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_PASSWORD, null);
    }

    /** What stands in a secret's field, as bytes that are overwritten once the engine has them; the field is emptied. */
    static byte[] taken(EditText field, boolean trim) {
        Editable typed = field.getText();
        byte[] secret = Secret.of(typed, trim);
        typed.clear();
        return secret;
    }

    /** A press through another app's window over ours is none, and the person is told why nothing happens. */
    @SuppressLint("ClickableViewAccessibility") // It only refuses: a click of an accessibility service is no touch.
    final void uncovered(Button press) {
        int covered = MotionEvent.FLAG_WINDOW_IS_OBSCURED | MotionEvent.FLAG_WINDOW_IS_PARTIALLY_OBSCURED;
        press.setOnTouchListener(
                (view, touch) -> {
                    if ((touch.getFlags() & covered) == 0) return false;
                    if (touch.getActionMasked() == MotionEvent.ACTION_DOWN) {
                        Toast.makeText(screen, R.string.covered, Toast.LENGTH_LONG).show();
                    }
                    return true;
                });
    }
}
