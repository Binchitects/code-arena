package codearena.shell;

import android.graphics.drawable.ColorDrawable;
import android.graphics.drawable.Drawable;
import android.graphics.drawable.GradientDrawable;
import android.graphics.drawable.InsetDrawable;
import android.graphics.drawable.StateListDrawable;
import android.util.Log;
import android.view.View;
import android.view.ViewGroup;
import android.widget.ArrayAdapter;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.ListView;
import android.widget.Switch;
import android.widget.TextView;
import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.nio.charset.StandardCharsets;
import java.text.DateFormat;
import java.util.Date;
import org.json.JSONArray;
import org.json.JSONObject;

/** The app's own: its settings, what it is, and whose work is in it. Drawn from the engine's show_settings. */
final class Own extends Parts {
    /** Made by scripts/android-licences.py. */
    private static final String LICENCES = "licences.txt";

    Own(Main screen, App app) {
        super(screen, app);
    }

    // ---- the settings ----

    View settings() {
        JSONObject m = app.settings;
        LinearLayout in = column();
        in.setPadding(0, dp(8), 0, dp(24));
        // While something is taken off, nothing else is, and nothing is connected that would go with it.
        boolean waits = !app.forgets.isEmpty();
        if (waits) {
            LinearLayout says = column();
            says.setPaddingRelative(sides(16), 0, sides(16), dp(8));
            in.addView(says);
            speaks(note(says, say(R.string.forgets)));
        }

        heading(in, R.string.computers);
        JSONArray computers = m.optJSONArray("computers");
        for (int i = 0; computers != null && i < computers.length(); i++) {
            JSONObject each = computers.optJSONObject(i);
            if (each == null) continue;
            computer(in, each, waits);
            between(in);
        }
        Row connect = row(in, Icon.ADD, say(R.string.pair_title), "", R.color.text, () -> app.go(Shown.What.FORM));
        leads(connect, Icon.NEXT);
        sleeps(connect, waits);

        apart(in);
        heading(in, R.string.arena);
        arena(in, m.optJSONObject("arena"), waits);

        apart(in);
        heading(in, R.string.this_phone);
        setting(in, Icon.ARCHIVE, R.string.keep, "keep");
        between(in);
        setting(in, Icon.SYNC, R.string.look_for_newer, "newer");
        between(in);
        row(in, Icon.LOCK, "", say(app.hasLock() ? R.string.locks : R.string.locks_not), R.color.text, null);

        apart(in);
        String version = screen.getString(R.string.version, App.word(m, "version"));
        String has = app.newer.isEmpty() ? version : screen.getString(R.string.newer, app.newer);
        Row about = row(in, Icon.INFO, say(R.string.about_open), has, R.color.text, () -> app.go(Shown.What.ABOUT));
        about.all.setId(R.id.open_about);
        leads(about, Icon.NEXT);

        divider(in, 0);
        Row all =
                row(
                        in,
                        Icon.TRASH,
                        say(R.string.forget_all),
                        "",
                        R.color.danger,
                        () ->
                                screen.sure(
                                        say(R.string.forget_all_sure),
                                        R.string.forget_all,
                                        () -> app.forget("everything", "")));
        over(all.all, 16);
        sleeps(all, waits);
        return frame(bar(R.string.settings, false), in, null);
    }

    /** A row that cannot be pressed now says so to a reader of the screen too. */
    private void sleeps(Row row, boolean waits) {
        row.all.setEnabled(!waits);
        if (waits) row.title.setTextColor(colour(R.color.muted));
    }

    private void arena(LinearLayout in, JSONObject arena, boolean waits) {
        if (arena == null) {
            Row signs = row(in, Icon.CLOUD, say(R.string.arena_title), "", R.color.text, app::arena);
            leads(signs, Icon.NEXT);
            sleeps(signs, waits);
            between(in);
            connection(in, say(R.string.connection_none), waits);
            return;
        }
        String user = Signs.seen(App.word(arena, "user"));
        String url = Signs.seen(App.word(arena, "url"));
        row(in, Icon.ACCOUNT, user.isEmpty() ? url : user, user.isEmpty() ? "" : url, R.color.text, null);
        between(in);
        connection(in, way(arena), waits);
        String key = App.word(arena, "key");
        if (!key.isEmpty()) {
            between(in);
            row(in, Icon.KEY, say(R.string.arena_key_name), Signs.seen(key), R.color.text, null);
        }
        between(in);
        Row out =
                row(
                        in,
                        Icon.SIGN_OUT,
                        say(R.string.sign_out),
                        "",
                        R.color.text,
                        () ->
                                screen.sure(
                                        say(R.string.sign_out_sure),
                                        R.string.sign_out,
                                        () -> app.forget("arena", "")));
        sleeps(out, waits);
    }

    private void connection(LinearLayout in, String line, boolean waits) {
        Row row = row(in, Icon.PLUG, say(R.string.connection), line, R.color.text, app::connection);
        row.all.setId(R.id.connection);
        leads(row, Icon.NEXT);
        sleeps(row, waits);
    }

    /** How the Arena that is signed in to is reached, in one line. */
    private String way(JSONObject arena) {
        Way way = new Way();
        App.fills(way, arena);
        String line = Signs.seen(way.line());
        if (line.isEmpty()) return say(R.string.connection_plain);
        if (way.cert == null) return line;
        String until = DateFormat.getDateInstance(DateFormat.MEDIUM).format(new Date(way.cert.until));
        return screen.getString(R.string.connection_until, line, until);
    }

    private void computer(LinearLayout in, JSONObject m, boolean waits) {
        String name = Signs.seen(App.word(m, "name"));
        long seen = m.optLong("seen");
        String when = "";
        if (seen > 0) {
            String at = DateFormat.getDateTimeInstance(DateFormat.MEDIUM, DateFormat.SHORT).format(new Date(seen));
            when = screen.getString(R.string.seen, at);
        }
        Row row = row(in, Icon.COMPUTER, name, when, R.color.text, null);
        Button forget =
                button(
                        row.all,
                        R.string.forget,
                        Look.FLAT,
                        v ->
                                screen.sure(
                                        screen.getString(R.string.forget_sure, name),
                                        R.string.forget,
                                        () -> app.forget("computer", App.word(m, "id"))));
        forget.setContentDescription(say(R.string.forget) + " " + name);
        forget.setLayoutParams(
                new LinearLayout.LayoutParams(
                        ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT));
        forget.setEnabled(!waits);
    }

    /** One of Android's switches, so that it is read as one, in the window's shape; the whole row presses it. */
    private void setting(LinearLayout in, String sign, int words, String name) {
        Switch view = new Switch(screen);
        view.setText(words);
        view.setTextSize(16);
        view.setTextColor(colour(R.color.text));
        view.setLineHeight(Math.round(view.getTextSize() * 1.35f));
        view.setMinHeight(dp(60));
        view.setPaddingRelative(sides(16), dp(10), sides(16), dp(10));
        Drawable icon = new Icon(screen, sign, dp(20), colour(R.color.muted));
        view.setCompoundDrawablesRelativeWithIntrinsicBounds(icon, null, null, null);
        view.setCompoundDrawablePadding(dp(12));
        view.setBackground(plain(0));
        view.setDefaultFocusHighlightEnabled(false);
        view.setTrackDrawable(track());
        view.setThumbDrawable(thumb());
        // The colours are in the drawables: without what Android's own look would lay over them.
        view.setTrackTintList(null);
        view.setThumbTintList(null);
        view.setSwitchMinWidth(dp(44));
        view.setSwitchPadding(dp(12));
        view.setThumbTextPadding(0);
        view.setShowText(false);
        view.setChecked(app.settings.optBoolean(name));
        view.setOnCheckedChangeListener((which, on) -> app.setting(name, on));
        in.addView(view);
    }

    private Drawable track() {
        GradientDrawable on = shape(R.color.accent, 0, 13);
        GradientDrawable off = shape(R.color.button2, R.color.edge, 13);
        on.setSize(dp(44), dp(26));
        off.setSize(dp(44), dp(26));
        return checked(on, off);
    }

    /** Half as wide as the track, so that it stands at its one end or at the other. */
    private Drawable thumb() {
        GradientDrawable on = shape(R.color.on_accent, 0, 9);
        GradientDrawable off = shape(R.color.muted, 0, 9);
        on.setSize(dp(18), dp(18));
        off.setSize(dp(18), dp(18));
        int side = dp(2);
        int over = dp(4);
        return checked(
                new InsetDrawable(on, side, over, side, over), new InsetDrawable(off, side, over, side, over));
    }

    private static Drawable checked(Drawable on, Drawable off) {
        StateListDrawable made = new StateListDrawable();
        made.addState(new int[] {android.R.attr.state_checked}, on);
        made.addState(new int[0], off);
        return made;
    }

    // ---- the way to the Arena that is signed in to ----

    View connection() {
        LinearLayout in = body();
        if (app.tried != null) {
            String text = App.word(app.tried, "text");
            boolean right = App.word(app.tried, "state").equals("ok");
            if (right) {
                speaks(box(in, Icon.CHECK, R.color.ok, R.color.line, text));
            } else {
                fails(in, text);
            }
        }
        Connect connect =
                new Connect(screen, app, app.connection, () -> App.word(app.arenaNow(), "url"), true);
        connect.parts(in);
        screen.connect = connect;
        Foot foot = foot(true);
        if (app.trying) foot.says(say(R.string.connection_trying));
        boolean failed = app.tried != null && !App.word(app.tried, "state").equals("ok");
        if (failed) {
            Button keep =
                    button(
                            foot.buttons,
                            R.string.connection_anyway,
                            Look.SECOND,
                            v -> {
                                if (connect.isRightOrShown()) app.tries(true);
                            });
            keep.setEnabled(!app.trying);
        }
        Button go =
                button(
                        foot.buttons,
                        failed ? R.string.try_again : R.string.connection_go,
                        Look.MAIN,
                        v -> {
                            if (connect.isRightOrShown()) app.tries(false);
                        });
        go.setId(R.id.connection_go);
        go.setEnabled(!app.trying);
        return frame(bar(R.string.connection_title, false), in, foot);
    }

    // ---- what it is ----

    View about() {
        LinearLayout in = column();
        in.setPadding(0, dp(24), 0, dp(24));
        mark(in, 72);
        TextView name = large(in, say(R.string.app_name), 22);
        over(name, 12);
        middle(muted(in, screen.getString(R.string.version, App.word(app.settings, "version")), 14), 4);
        over(divider(in, 0), 24);
        if (!app.newer.isEmpty()) {
            String newer = screen.getString(R.string.newer, app.newer);
            Row out = row(in, Icon.NEWER, newer, say(R.string.newer_page), R.color.text, screen::newerPage);
            leads(out, Icon.OUTSIDE);
            between(in);
        }
        Row licences =
                row(
                        in,
                        Icon.LAW,
                        say(R.string.licences),
                        say(R.string.licence),
                        R.color.text,
                        () -> app.go(Shown.What.LICENCES));
        licences.all.setId(R.id.open_licences);
        leads(licences, Icon.NEXT);
        divider(in, 0);
        String fault = App.word(app.settings, "fault");
        if (!fault.isEmpty()) {
            LinearLayout last = column();
            last.setPaddingRelative(sides(16), 0, sides(16), 0);
            in.addView(last);
            label(last, R.string.last_fault, 16);
            over(code(last, fault, 13), 6);
        }
        return frame(bar(R.string.about, false), in, null);
    }

    /** Some hundred thousand signs: a list, which draws only what is in sight. */
    View licences() {
        LinearLayout all = column();
        all.setBackgroundColor(colour(R.color.panel));
        all.addView(bar(R.string.licences, false));
        ListView list = new ListView(screen);
        list.setDivider(null);
        list.setSelector(new ColorDrawable(0));
        list.setPaddingRelative(sides(16), dp(8), sides(16), dp(24));
        list.setClipToPadding(false);
        list.setScrollBarSize(dp(4));
        String[] parts = read().split("\n\n+");
        list.setAdapter(
                new ArrayAdapter<String>(screen, R.layout.words, parts) {
                    /** Whose a licence is stands out from its text: the first of all, and after each line of stars. */
                    @Override
                    public View getView(int at, View was, ViewGroup under) {
                        TextView view = (TextView) super.getView(at, was, under);
                        boolean whose = at == 0 || parts[at - 1].equals("* * *");
                        view.setTextColor(colour(whose ? R.color.text : R.color.muted));
                        return view;
                    }
                });
        all.addView(list, rest());
        return all;
    }

    private String read() {
        try (InputStream file = screen.getAssets().open(LICENCES)) {
            ByteArrayOutputStream all = new ByteArrayOutputStream();
            byte[] part = new byte[16 * 1024];
            for (int n = file.read(part); n > 0; n = file.read(part)) all.write(part, 0, n);
            return new String(all.toByteArray(), StandardCharsets.UTF_8);
        } catch (IOException e) {
            Log.w("codearena", "the licences", e);
            return say(R.string.licence);
        }
    }
}
