package codearena.shell;

import android.util.Log;
import android.view.View;
import android.view.ViewGroup;
import android.widget.ArrayAdapter;
import android.widget.LinearLayout;
import android.widget.ListView;
import android.widget.Switch;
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

    View settings() {
        JSONObject m = app.settings;
        LinearLayout in = column();
        title(in, say(R.string.settings));
        newer(in);
        // While something is taken off, nothing else is, and nothing is connected that would go with it.
        boolean waits = !app.forgets.isEmpty();
        if (waits) speaks(text(in, say(R.string.forgets)));

        heading(in, R.string.computers);
        JSONArray computers = m.optJSONArray("computers");
        if (computers == null || computers.length() == 0) text(in, say(R.string.no_computer));
        for (int i = 0; computers != null && i < computers.length(); i++) {
            JSONObject each = computers.optJSONObject(i);
            if (each != null) computer(in, each, waits);
        }
        button(in, R.string.pair_title, v -> app.go(Shown.What.FORM)).setEnabled(!waits);

        heading(in, R.string.arena);
        JSONObject arena = m.optJSONObject("arena");
        if (arena == null) {
            text(in, say(R.string.no_arena));
            button(in, R.string.sign_in, v -> app.arena()).setEnabled(!waits);
        } else {
            text(in, App.word(arena, "url"));
            if (!App.word(arena, "user").isEmpty()) text(in, App.word(arena, "user"));
            String key = App.word(arena, "key");
            if (!key.isEmpty()) text(in, screen.getString(R.string.arena_key_name, key));
            button(
                            in,
                            R.string.sign_out,
                            v ->
                                    screen.sure(
                                            say(R.string.sign_out_sure),
                                            R.string.sign_out,
                                            () -> app.forget("arena", "")))
                    .setEnabled(!waits);
        }

        heading(in, R.string.this_phone);
        setting(in, R.string.keep, "keep");
        setting(in, R.string.look_for_newer, "newer");
        text(in, say(app.hasLock() ? R.string.locks : R.string.locks_not));
        button(
                        in,
                        R.string.forget_all,
                        v ->
                                screen.sure(
                                        say(R.string.forget_all_sure),
                                        R.string.forget_all,
                                        () -> app.forget("everything", "")))
                .setEnabled(!waits);

        button(in, R.string.about, v -> app.go(Shown.What.ABOUT));
        button(in, R.string.close, v -> app.back());
        return scrolls(in);
    }

    private void computer(LinearLayout in, JSONObject m, boolean waits) {
        String name = Signs.seen(App.word(m, "name"));
        long seen = m.optLong("seen");
        String when = "";
        if (seen > 0) {
            String at = DateFormat.getDateTimeInstance(DateFormat.MEDIUM, DateFormat.SHORT).format(new Date(seen));
            when = "\n" + screen.getString(R.string.seen, at);
        }
        text(in, name + when);
        button(
                        in,
                        R.string.forget,
                        v ->
                                screen.sure(
                                        screen.getString(R.string.forget_sure, name),
                                        R.string.forget,
                                        () -> app.forget("computer", App.word(m, "id"))))
                .setEnabled(!waits);
    }

    private void setting(LinearLayout in, int words, String name) {
        Switch view = new Switch(screen);
        view.setText(words);
        view.setTextSize(16);
        view.setMinHeight(dp(48));
        view.setPadding(0, dp(6), 0, dp(6));
        view.setChecked(app.settings.optBoolean(name));
        view.setOnCheckedChangeListener((which, on) -> app.setting(name, on));
        in.addView(view);
    }

    /** A newer version of the app is out: its page opens in the browser, and Android asks the rest. */
    private void newer(LinearLayout in) {
        if (app.newer.isEmpty()) return;
        text(in, screen.getString(R.string.newer, app.newer));
        button(in, R.string.newer_page, v -> screen.newerPage());
    }

    View about() {
        LinearLayout in = column();
        title(in, say(R.string.app_name));
        text(in, screen.getString(R.string.version, App.word(app.settings, "version")));
        newer(in);
        text(in, say(R.string.licence));
        button(in, R.string.licences, v -> app.go(Shown.What.LICENCES));
        String fault = App.word(app.settings, "fault");
        if (!fault.isEmpty()) {
            text(in, say(R.string.last_fault));
            whole(in, fault, true);
        }
        button(in, R.string.close, v -> app.back());
        return scrolls(in);
    }

    /** Some hundred thousand signs: a list, which draws only what is in sight. */
    View licences() {
        LinearLayout in = column();
        title(in, say(R.string.licences));
        ListView list = new ListView(screen);
        list.setDivider(null);
        list.setAdapter(new ArrayAdapter<>(screen, R.layout.words, read().split("\n\n+")));
        in.addView(list, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1));
        button(in, R.string.close, v -> app.back());
        return in;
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
