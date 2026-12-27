package codearena.shell;

import android.annotation.SuppressLint;
import android.content.res.ColorStateList;
import android.content.res.Configuration;
import android.graphics.Typeface;
import android.graphics.drawable.Drawable;
import android.graphics.drawable.GradientDrawable;
import android.graphics.drawable.StateListDrawable;
import android.graphics.text.LineBreaker;
import android.text.Editable;
import android.text.InputType;
import android.text.Layout;
import android.text.SpannableString;
import android.text.Spanned;
import android.text.TextWatcher;
import android.text.style.ImageSpan;
import android.view.Gravity;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.accessibility.AccessibilityNodeInfo;
import android.view.inputmethod.EditorInfo;
import android.widget.Button;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;
import java.util.function.Consumer;

/**
 * What the shell's own screens are made of: the window's surfaces, signs and buttons, laid out for a thumb. The colours
 * are in res/values and res/values-night; nothing here is Android's own look.
 */
abstract class Parts {
    /** How a button looks: the one a screen is for, another, words alone, one that takes something away. */
    enum Look {
        MAIN,
        SECOND,
        FLAT,
        BAD
    }

    /** Turned, a phone has less height than this and more width than that: the foot is one row then. */
    private static final int LOW = 460;

    private static final int WIDE = 560;

    /** The widest a screen's words are, on a tablet. */
    private static final int MOST = 640;

    static final int NORMAL = 400;
    static final int MEDIUM = 500;
    static final int BOLD = 600;

    final Main screen;
    final App app;

    Parts(Main screen, App app) {
        this.screen = screen;
        this.app = app;
    }

    final int dp(float size) {
        return Math.round(size * screen.getResources().getDisplayMetrics().density);
    }

    final int colour(int id) {
        return screen.getColor(id);
    }

    final String say(int words) {
        return screen.getString(words);
    }

    final Configuration now() {
        return screen.getResources().getConfiguration();
    }

    final boolean isLow() {
        return now().screenHeightDp < LOW && now().screenWidthDp >= WIDE;
    }

    // ---- shapes ----

    /** Filled, with a line around it; stroke: 0 for none. */
    final GradientDrawable shape(int fill, int stroke, float round) {
        GradientDrawable made = new GradientDrawable();
        if (fill != 0) made.setColor(colour(fill));
        made.setCornerRadius(dp(round));
        if (stroke != 0) made.setStroke(dp(1), colour(stroke));
        return made;
    }

    private GradientDrawable focused(int fill, float round) {
        GradientDrawable made = shape(fill, 0, round);
        made.setStroke(dp(2), colour(R.color.accent));
        return made;
    }

    private StateListDrawable pressable(int fill, int pressed, int stroke, float round) {
        StateListDrawable made = new StateListDrawable();
        made.setExitFadeDuration(0);
        made.addState(new int[] {-android.R.attr.state_enabled}, shape(R.color.code, R.color.line, round));
        made.addState(new int[] {android.R.attr.state_pressed}, shape(pressed, stroke, round));
        made.addState(new int[] {android.R.attr.state_focused}, focused(fill, round));
        made.addState(new int[0], shape(fill, stroke, round));
        return made;
    }

    /** Nothing to be seen but while it is pressed, or chosen by a keyboard. */
    final Drawable plain(float round) {
        StateListDrawable made = new StateListDrawable();
        made.addState(new int[] {-android.R.attr.state_enabled}, shape(0, 0, round));
        made.addState(new int[] {android.R.attr.state_pressed}, shape(R.color.row_pressed, 0, round));
        made.addState(new int[] {android.R.attr.state_focused}, focused(0, round));
        made.addState(new int[0], shape(0, 0, round));
        return made;
    }

    // ---- a screen: its bar, what scrolls, its foot ----

    /** What stands in a screen, from top to bottom. */
    final LinearLayout column() {
        LinearLayout in = new LinearLayout(screen);
        in.setOrientation(LinearLayout.VERTICAL);
        return in;
    }

    final LinearLayout body() {
        LinearLayout in = column();
        in.setPaddingRelative(sides(16), dp(16), sides(16), dp(24));
        return in;
    }

    /** The room at both sides: on a wide screen what stands there is no wider than words are read well. */
    final int sides(int least) {
        return Math.max(dp(least), dp((now().screenWidthDp - MOST) / 2f + least));
    }

    /**
     * The name of a screen, and the key that leads out of it: "Close" where something is given up, else "Back". As high
     * as the page's (.ph-head in phone.css), its line in it, and the key and the name stand where they stand there.
     */
    final View bar(String name, boolean closes, Runnable out) {
        LinearLayout all = column();
        all.setBackgroundColor(colour(R.color.chrome));
        LinearLayout row = new LinearLayout(screen);
        row.setGravity(Gravity.CENTER_VERTICAL);
        row.setMinimumHeight(dp(56) - dp(1));
        row.setPaddingRelative(0, 0, dp(12), 0);
        ImageView key = key(row, closes ? Icon.CLOSE : Icon.BACK, closes ? R.string.close : R.string.back, out);
        key.setId(closes ? R.id.bar_close : R.id.bar_back);
        TextView words = words(row, name, 17, BOLD, R.color.text, 1.25f);
        words.setMaxLines(2);
        words.setPaddingRelative(0, dp(6), 0, dp(6));
        words.setLayoutParams(new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1));
        all.addView(row);
        divider(all, 0);
        return all;
    }

    final View bar(int name, boolean closes) {
        return bar(say(name), closes, app::back);
    }

    /** A sign that is pressed; what it does is said to a reader of the screen. */
    final ImageView key(ViewGroup in, String sign, int says, Runnable pressed) {
        ImageView view = new ImageView(screen);
        view.setImageDrawable(new Icon(screen, sign, dp(20), colour(R.color.text)));
        view.setScaleType(ImageView.ScaleType.CENTER);
        view.setBackground(plain(8));
        view.setDefaultFocusHighlightEnabled(false);
        view.setContentDescription(say(says));
        view.setOnClickListener(v -> pressed.run());
        acts(view, Button.class);
        in.addView(view, new LinearLayout.LayoutParams(dp(48), dp(48)));
        return view;
    }

    final View frame(View bar, LinearLayout in, Foot foot) {
        return frame(bar, in, foot, R.color.panel);
    }

    /** ground: the colour of a screen with a bar, or of one that stands for itself. bar, foot: null for none. */
    final View frame(View bar, LinearLayout in, Foot foot, int ground) {
        LinearLayout all = column();
        all.setBackgroundColor(colour(ground));
        if (bar != null) {
            all.addView(bar);
        } else {
            // Android's bars lie against it (Main.bars).
            all.setTag(ground);
        }
        ScrollView scroll = new ScrollView(screen);
        scroll.setId(R.id.scroll);
        scroll.setFillViewport(true);
        scroll.setScrollBarSize(dp(4));
        scroll.addView(in);
        all.addView(scroll, rest());
        if (foot != null) all.addView(foot.all);
        return all;
    }

    /** What is left of the height. */
    static LinearLayout.LayoutParams rest() {
        return new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1);
    }

    /** What stands under a screen and does not scroll: a line, and one button or two. */
    static final class Foot {
        final LinearLayout all;
        final TextView line;
        final Twins buttons;

        /** The line's room is there also while it says nothing: no button moves under a finger. */
        private final boolean kept;

        private Foot(LinearLayout all, TextView line, Twins buttons, boolean kept) {
            this.all = all;
            this.line = line;
            this.buttons = buttons;
            this.kept = kept;
        }

        void says(String words) {
            line.setText(words);
            line.setVisibility(!words.isEmpty() ? View.VISIBLE : kept ? View.INVISIBLE : View.GONE);
        }
    }

    final Foot foot(boolean kept) {
        LinearLayout all = column();
        all.setBackgroundColor(colour(R.color.panel));
        divider(all, 0);
        LinearLayout in = column();
        in.setPaddingRelative(sides(16), dp(10), sides(16), dp(12));
        all.addView(in);
        TextView line = words(in, "", 13, NORMAL, R.color.muted, 1.45f);
        speaks(line);
        Twins buttons = new Twins(screen, dp(8));
        in.addView(buttons);
        if (isLow()) {
            in.setOrientation(LinearLayout.HORIZONTAL);
            in.setGravity(Gravity.CENTER_VERTICAL);
            line.setLayoutParams(new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1));
            buttons.setLayoutParams(new LinearLayout.LayoutParams(dp(360), ViewGroup.LayoutParams.WRAP_CONTENT));
            // Its room is beside the buttons and moves none of them.
            Foot low = new Foot(all, line, buttons, true);
            low.says("");
            return low;
        }
        line.setPadding(0, 0, 0, dp(8));
        Foot made = new Foot(all, line, buttons, kept);
        made.says("");
        return made;
    }

    // ---- words ----

    final TextView words(ViewGroup in, String text, float size, int weight, int colour, float line) {
        TextView view = new TextView(screen);
        view.setText(text);
        view.setTextSize(size);
        view.setTypeface(Typeface.create(Typeface.DEFAULT, weight, false));
        view.setTextColor(colour(colour));
        view.setLineHeight(Math.round(view.getTextSize() * line));
        view.setTextDirection(View.TEXT_DIRECTION_FIRST_STRONG);
        view.setTextAlignment(View.TEXT_ALIGNMENT_VIEW_START);
        in.addView(view);
        return view;
    }

    /** The name inside a screen. */
    final TextView title(LinearLayout in, String words) {
        TextView view = words(in, words, 20, BOLD, R.color.text, 1.3f);
        view.setAccessibilityHeading(true);
        return view;
    }

    /** The name of a screen that stands for itself, in the middle. */
    final TextView large(LinearLayout in, String words, float size) {
        TextView view = words(in, words, size, 700, R.color.text, 1.3f);
        view.setAccessibilityHeading(true);
        middle(view, 24);
        return view;
    }

    static void middle(TextView view) {
        view.setTextAlignment(View.TEXT_ALIGNMENT_CENTER);
    }

    final void middle(TextView view, int over) {
        middle(view);
        over(view, over);
    }

    final TextView text(LinearLayout in, String words) {
        return words(in, words, 16, NORMAL, R.color.text, 1.5f);
    }

    final TextView muted(LinearLayout in, String words, float size) {
        return words(in, words, size, NORMAL, R.color.muted, 1.45f);
    }

    /** Over a group of rows. */
    final TextView heading(LinearLayout in, int words) {
        TextView view = words(in, say(words), 12, BOLD, R.color.text, 1.3f);
        view.setAllCaps(true);
        view.setLetterSpacing(0.05f);
        view.setGravity(Gravity.CENTER_VERTICAL);
        view.setMinHeight(dp(40));
        view.setPaddingRelative(sides(16), 0, sides(16), 0);
        view.setAccessibilityHeading(true);
        return view;
    }

    /** Words the person decides by: every sign of them, none added at a line's end, and those that hide are named. */
    final TextView whole(LinearLayout in, String words, boolean code) {
        return whole(text(in, Signs.seen(words)), code);
    }

    final TextView whole(TextView view, boolean code) {
        view.setHyphenationFrequency(Layout.HYPHENATION_FREQUENCY_NONE);
        view.setBreakStrategy(LineBreaker.BREAK_STRATEGY_SIMPLE);
        view.setTextIsSelectable(true);
        if (code) mono(view, 14);
        return view;
    }

    /** Signs of one width, always from left to right. */
    final void mono(TextView view, float size) {
        view.setTypeface(Typeface.MONOSPACE);
        view.setTextSize(size);
        view.setLineHeight(Math.round(view.getTextSize() * 1.6f));
        view.setTextDirection(View.TEXT_DIRECTION_LTR);
    }

    /** Code in a box of its own, as it is. */
    final TextView code(LinearLayout in, String words, float size) {
        TextView view = whole(in, words, true);
        mono(view, size);
        view.setBackground(shape(R.color.editor, R.color.edge, 8));
        view.setPaddingRelative(dp(12), dp(12), dp(12), dp(12));
        return view;
    }

    static TextView speaks(TextView view) {
        view.setAccessibilityLiveRegion(View.ACCESSIBILITY_LIVE_REGION_POLITE);
        return view;
    }

    /** The room over a part. */
    final void over(View view, int size) {
        ViewGroup.MarginLayoutParams at = (ViewGroup.MarginLayoutParams) view.getLayoutParams();
        at.topMargin = dp(size);
        view.setLayoutParams(at);
    }

    /** A line across; from: how far from the start it begins. */
    final View divider(LinearLayout in, int from) {
        View line = new View(screen);
        line.setBackgroundColor(colour(R.color.line));
        LinearLayout.LayoutParams at =
                new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, Math.max(1, dp(1)));
        at.setMarginStart(from);
        in.addView(line, at);
        return line;
    }

    // ---- signs ----

    final ImageView icon(ViewGroup in, String sign, int size, int colour) {
        ImageView view = new ImageView(screen);
        view.setImageDrawable(new Icon(screen, sign, dp(size), colour(colour)));
        view.setScaleType(ImageView.ScaleType.CENTER);
        view.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
        in.addView(view, new LinearLayout.LayoutParams(dp(size), dp(size)));
        return view;
    }

    /** The app's own mark. */
    final void mark(LinearLayout in, int size) {
        ImageView view = new ImageView(screen);
        view.setImageResource(R.drawable.mark);
        view.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
        LinearLayout.LayoutParams at = new LinearLayout.LayoutParams(dp(size), dp(size));
        at.gravity = Gravity.CENTER_HORIZONTAL;
        in.addView(view, at);
    }

    /** A sign in a ring: how something ended. */
    final void ended(LinearLayout in, String sign, int colour) {
        ImageView view = icon(in, sign, 28, colour);
        GradientDrawable ring = new GradientDrawable();
        ring.setShape(GradientDrawable.OVAL);
        ring.setStroke(dp(2), colour(colour));
        view.setBackground(ring);
        LinearLayout.LayoutParams at = new LinearLayout.LayoutParams(dp(72), dp(72));
        at.gravity = Gravity.CENTER_HORIZONTAL;
        view.setLayoutParams(at);
    }

    final Ring ring(ViewGroup in, int size) {
        Ring ring = new Ring(screen, dp(size), dp(2), colour(R.color.line), colour(R.color.accent));
        LinearLayout.LayoutParams at = new LinearLayout.LayoutParams(dp(size), dp(size));
        at.gravity = Gravity.CENTER;
        in.addView(ring, at);
        return ring;
    }

    // ---- buttons ----

    final Button button(ViewGroup in, int words, Look look, View.OnClickListener pressed) {
        return button(in, say(words), look, pressed);
    }

    final Button button(ViewGroup in, String words, Look look, View.OnClickListener pressed) {
        Button view = new Button(screen);
        view.setText(words);
        view.setAllCaps(false);
        view.setTextSize(look == Look.FLAT ? 15 : 16);
        view.setTypeface(Typeface.create(Typeface.DEFAULT, look == Look.MAIN ? BOLD : MEDIUM, false));
        view.setGravity(Gravity.CENTER);
        view.setMinWidth(0);
        view.setMinimumWidth(0);
        view.setMinHeight(dp(48));
        view.setMinimumHeight(dp(48));
        view.setPaddingRelative(dp(12), dp(8), dp(12), dp(8));
        // Without Android's own shadow, colour and outline.
        view.setStateListAnimator(null);
        view.setElevation(0);
        view.setDefaultFocusHighlightEnabled(false);
        view.setTextColor(
                new ColorStateList(
                        new int[][] {{-android.R.attr.state_enabled}, {}},
                        new int[] {colour(R.color.muted), colour(ink(look))}));
        view.setBackground(ground(look));
        view.setOnClickListener(pressed);
        in.addView(view);
        return view;
    }

    static int ink(Look look) {
        switch (look) {
            case MAIN:
                return R.color.on_accent;
            case FLAT:
                return R.color.link;
            case BAD:
                return R.color.danger;
            default:
                return R.color.text;
        }
    }

    private Drawable ground(Look look) {
        switch (look) {
            case MAIN:
                return pressable(R.color.accent, R.color.accent_pressed, 0, 8);
            case FLAT:
                return plain(8);
            default:
                return pressable(R.color.button2, R.color.button2_pressed, R.color.edge, 8);
        }
    }

    /** A sign before a button's words; a reader of the screen is given the words alone. */
    final Button with(Button button, String sign, Look look) {
        CharSequence words = button.getText();
        SpannableString all = new SpannableString("   " + words);
        Icon icon = new Icon(screen, sign, dp(18), colour(ink(look)));
        icon.setBounds(0, 0, icon.getIntrinsicWidth(), icon.getIntrinsicHeight());
        all.setSpan(new ImageSpan(icon, ImageSpan.ALIGN_CENTER), 0, 1, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
        button.setText(all);
        button.setContentDescription(words);
        return button;
    }

    /** What a view of ours is to a reader of the screen. */
    static void acts(View view, Class<? extends View> as) {
        view.setAccessibilityDelegate(
                new View.AccessibilityDelegate() {
                    @Override
                    public void onInitializeAccessibilityNodeInfo(View host, AccessibilityNodeInfo info) {
                        super.onInitializeAccessibilityNodeInfo(host, info);
                        info.setClassName(as.getName());
                    }
                });
    }

    // ---- boxes ----

    /** Words with a sign, set apart: a note, a warning, a fault. */
    final TextView box(LinearLayout in, String sign, int ink, int stroke, String words) {
        LinearLayout all = new LinearLayout(screen);
        all.setBackground(shape(R.color.code, stroke, 8));
        all.setPaddingRelative(dp(14), dp(10), dp(14), dp(10));
        in.addView(all);
        over(all, 16);
        ImageView icon = icon(all, sign, 18, ink);
        LinearLayout.LayoutParams at = new LinearLayout.LayoutParams(dp(18), dp(20));
        at.setMarginEnd(dp(10));
        icon.setLayoutParams(at);
        TextView view = words(all, words, 14, NORMAL, R.color.text, 1.45f);
        view.setLayoutParams(new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1));
        return view;
    }

    final TextView note(LinearLayout in, String words) {
        return box(in, Icon.INFO, R.color.muted, R.color.line, words);
    }

    final TextView warns(LinearLayout in, String words) {
        return box(in, Icon.WARNING, R.color.warn, R.color.ask_edge, words);
    }

    final TextView fails(LinearLayout in, String words) {
        TextView view = box(in, Icon.ERROR, R.color.danger, R.color.line, words);
        speaks(view);
        return view;
    }

    /** Facts under one another, each with its name. */
    final LinearLayout card(LinearLayout in) {
        LinearLayout all = column();
        all.setBackground(shape(R.color.raised, R.color.edge, 10));
        in.addView(all);
        over(all, 16);
        return all;
    }

    /** One fact of a card: its name, and the room for what it is. */
    final LinearLayout fact(LinearLayout card, int name) {
        if (card.getChildCount() > 0) divider(card, 0);
        LinearLayout in = column();
        in.setPaddingRelative(dp(14), dp(11), dp(14), dp(11));
        card.addView(in);
        muted(in, say(name), 13);
        return in;
    }

    /** A certificate's number as it is compared: four lines, read out pair by pair. */
    final TextView number(LinearLayout in, String sha256) {
        TextView view = whole(in, Signs.lines(sha256), true);
        view.setContentDescription(Signs.aloud(sha256));
        return view;
    }

    // ---- rows ----

    /** A row of a list, and what of it is changed later. */
    static final class Row {
        final LinearLayout all;
        final TextView title;

        private Row(LinearLayout all, TextView title) {
            this.all = all;
            this.title = title;
        }
    }

    /** sign, title and a line under it, empty for none; pressed: null for a row that only tells. */
    final Row row(LinearLayout in, String sign, String title, String line, int ink, Runnable pressed) {
        LinearLayout all = new LinearLayout(screen);
        all.setGravity(Gravity.CENTER_VERTICAL);
        all.setMinimumHeight(dp(60));
        all.setPaddingRelative(sides(16), dp(10), sides(16), dp(10));
        ImageView icon = icon(all, sign, 20, ink == R.color.text ? R.color.muted : ink);
        ((LinearLayout.LayoutParams) icon.getLayoutParams()).setMarginEnd(dp(12));
        LinearLayout words = column();
        all.addView(words, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1));
        TextView name = words(words, title, 16, NORMAL, ink, 1.35f);
        if (title.isEmpty()) name.setVisibility(View.GONE);
        if (!line.isEmpty()) muted(words, line, 13);
        if (pressed != null) {
            all.setBackground(plain(0));
            all.setDefaultFocusHighlightEnabled(false);
            all.setFocusable(true);
            all.setOnClickListener(v -> pressed.run());
            acts(all, Button.class);
        }
        in.addView(all);
        return new Row(all, name);
    }

    /** A sign at a row's end: where a press leads. */
    final void leads(Row row, String sign) {
        ImageView icon = icon(row.all, sign, 18, R.color.muted);
        ((LinearLayout.LayoutParams) icon.getLayoutParams()).setMarginStart(dp(12));
    }

    /** Between two rows of a group. */
    final void between(LinearLayout in) {
        divider(in, sides(16) + dp(32));
    }

    /** Between two groups. */
    final void apart(LinearLayout in) {
        divider(in, 0);
        View room = new View(screen);
        in.addView(room, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, dp(8)));
    }

    // ---- fields ----

    /** What is wrong with a field, under it: nothing is seen of it before there is something. */
    static final class Fault {
        private final LinearLayout all;
        private final TextView words;
        private final EditText field;

        private Fault(LinearLayout all, TextView words, EditText field) {
            this.all = all;
            this.words = words;
            this.field = field;
        }

        void says(String text) {
            if (words.getText().toString().equals(text)) return;
            words.setText(text);
            all.setVisibility(text.isEmpty() ? View.GONE : View.VISIBLE);
            field.setAccessibilityDelegate(
                    new View.AccessibilityDelegate() {
                        @Override
                        public void onInitializeAccessibilityNodeInfo(View host, AccessibilityNodeInfo info) {
                            super.onInitializeAccessibilityNodeInfo(host, info);
                            info.setContentInvalid(!text.isEmpty());
                            info.setError(text.isEmpty() ? null : text);
                        }
                    });
        }
    }

    final Fault fault(LinearLayout in, EditText field) {
        LinearLayout all = new LinearLayout(screen);
        all.setVisibility(View.GONE);
        in.addView(all);
        over(all, 6);
        ImageView icon = icon(all, Icon.ERROR, 16, R.color.danger);
        LinearLayout.LayoutParams at = new LinearLayout.LayoutParams(dp(16), dp(19));
        at.setMarginEnd(dp(6));
        icon.setLayoutParams(at);
        TextView words = words(all, "", 13, NORMAL, R.color.danger, 1.45f);
        speaks(words);
        words.setLayoutParams(new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1));
        return new Fault(all, words, field);
    }

    final TextView label(LinearLayout in, int words, int over) {
        TextView view = words(in, say(words), 14, MEDIUM, R.color.text, 1.3f);
        over(view, over);
        return view;
    }

    final void help(LinearLayout in, int words) {
        over(muted(in, say(words), 13), 6);
    }

    /**
     * A field and its label. No keyboard learns what is typed, no box fills it in by itself, and it is not among what
     * Android keeps of a screen it puts away. typed: hears each change, or null.
     */
    final EditText field(LinearLayout in, int id, int label, String value, int type, Consumer<String> typed) {
        label(in, label, 16).setLabelFor(id);
        EditText field = bare(id, value, type, typed);
        StateListDrawable ground = new StateListDrawable();
        ground.addState(new int[] {android.R.attr.state_focused}, focused(R.color.input, 8));
        ground.addState(new int[0], shape(R.color.input, R.color.edge, 8));
        field.setBackground(ground);
        field.setPaddingRelative(dp(14), dp(10), dp(14), dp(10));
        in.addView(field);
        over(field, 6);
        return field;
    }

    private EditText bare(int id, String value, int type, Consumer<String> typed) {
        EditText field = new EditText(screen);
        field.setId(id);
        field.setSaveEnabled(false);
        field.setInputType(type);
        field.setText(value);
        field.setTextSize(16);
        field.setTextColor(colour(R.color.text));
        field.setHintTextColor(colour(R.color.muted));
        GradientDrawable caret = shape(R.color.accent, 0, 1);
        caret.setSize(dp(2), dp(20));
        field.setTextCursorDrawable(caret);
        field.setBackground(null);
        field.setMinHeight(dp(48));
        field.setMinimumHeight(dp(48));
        field.setDefaultFocusHighlightEnabled(false);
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
        return field;
    }

    /** A field with words before and after it, in the one shape; given is its label, which can say them too. */
    final TextView field(
            LinearLayout in,
            int id,
            int label,
            String before,
            String after,
            String value,
            int type,
            Consumer<String> typed) {
        TextView name = label(in, label, 16);
        name.setLabelFor(id);
        LinearLayout all = new LinearLayout(screen);
        all.setGravity(Gravity.CENTER_VERTICAL);
        StateListDrawable ground = new StateListDrawable();
        ground.addState(new int[] {android.R.attr.state_activated}, focused(R.color.input, 8));
        ground.addState(new int[0], shape(R.color.input, R.color.edge, 8));
        all.setBackground(ground);
        all.setPaddingRelative(dp(14), 0, dp(14), 0);
        in.addView(all);
        over(all, 6);
        TextView first = words(all, before, 16, NORMAL, R.color.muted, 1.35f);
        first.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
        EditText field = bare(id, value, type, typed);
        field.setPaddingRelative(dp(8), dp(10), dp(8), dp(10));
        field.setOnFocusChangeListener((view, has) -> all.setActivated(has));
        all.addView(field, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1));
        TextView last = words(all, after, 13, NORMAL, R.color.muted, 1.35f);
        last.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
        return name;
    }

    /** For what is pasted: many lines, in signs of one width. */
    final EditText area(LinearLayout in, int id, int label, int high) {
        int type =
                InputType.TYPE_CLASS_TEXT
                        | InputType.TYPE_TEXT_FLAG_MULTI_LINE
                        | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS;
        // What is in it is a secret, or may be one: it is held by the field alone, as a password is.
        EditText field = field(in, id, label, "", type, null);
        mono(field, 14);
        field.setGravity(Gravity.TOP | Gravity.START);
        field.setMinHeight(dp(high));
        field.setMinimumHeight(dp(high));
        field.setMaxLines(12);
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

    // ---- over it ----

    /** One thing over another in the same room. */
    final FrameLayout layers(View... views) {
        FrameLayout all = new FrameLayout(screen);
        for (View each : views) all.addView(each);
        return all;
    }

    /** A press through another app's window over ours is none, and the person is told why nothing happens. */
    @SuppressLint("ClickableViewAccessibility") // It only refuses: a click of an accessibility service is no touch.
    final void uncovered(Button press, Foot foot) {
        int covered = MotionEvent.FLAG_WINDOW_IS_OBSCURED | MotionEvent.FLAG_WINDOW_IS_PARTIALLY_OBSCURED;
        press.setOnTouchListener(
                (view, touch) -> {
                    if ((touch.getFlags() & covered) == 0) return false;
                    if (touch.getActionMasked() == MotionEvent.ACTION_DOWN) foot.says(say(R.string.covered));
                    return true;
                });
    }
}
