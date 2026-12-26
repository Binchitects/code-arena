package codearena.shell;

import android.app.Application;
import android.content.pm.PackageManager;
import android.os.Build;
import android.os.CancellationSignal;
import android.os.Handler;
import android.os.Looper;
import android.provider.Settings;
import android.util.Log;
import android.widget.Toast;
import java.nio.charset.StandardCharsets;
import java.util.Arrays;
import java.util.concurrent.Executor;
import java.util.concurrent.Executors;
import org.json.JSONException;
import org.json.JSONObject;

/**
 * The app's process: starts the engine once, holds what of the shell's own is shown, and hands both what they say to
 * each other. The screen may be made anew at any time; what is here stays.
 */
public final class App extends Application implements Engine.Calls {
    private final Handler main = new Handler(Looper.getMainLooper());

    /** The shell's own thread: the keystore's work, and the lines for the engine in their order. */
    private final Executor own = Executors.newSingleThreadExecutor(work -> new Thread(work, "shell"));

    private final Out out = new Out(own, Engine::shell);
    private Keys keys;
    private Notices notices;

    /** Whether the engine runs. Without it nothing is said to it: its library may not even be there. */
    private volatile boolean runs;

    /** The screen that is there, or null. Written on the main thread alone, as all that follows. */
    private volatile Main screen;

    private boolean front;

    final Shown shown = new Shown();

    /** The sheet and the pairing that are drawn, as the engine said them. */
    JSONObject sheet = new JSONObject();

    JSONObject pairing = new JSONObject();

    /** The fingerprint that is asked for now, and for which sheet. */
    private CancellationSignal asked;

    private long askedFor;

    /** What the lasting notice says, or null. */
    private String notice;

    /** The words of a fault the engine did not come back from by itself, or null. */
    private String down;

    @Override
    public void onCreate() {
        super.onCreate();
        keys = new Keys(this);
        notices = new Notices(this);
        try {
            Engine.start(setup(), this);
            runs = true;
            out.begin(keys::line);
        } catch (IllegalStateException | LinkageError e) {
            Log.e("codearena", "the engine did not start", e);
        }
    }

    private byte[] setup() {
        String name = null;
        try {
            name = Settings.Global.getString(getContentResolver(), Settings.Global.DEVICE_NAME);
        } catch (RuntimeException e) {
            // A phone that keeps its name to itself: the model's name stands in, and the app starts.
            Log.w("codearena", "the phone's name", e);
        }
        String version = "";
        try {
            version = getPackageManager().getPackageInfo(getPackageName(), 0).versionName;
        } catch (PackageManager.NameNotFoundException e) {
            Log.w("codearena", "this app's own version", e);
        }
        return Line.setup(
                getNoBackupFilesDir().getAbsolutePath(),
                name == null || name.isEmpty() ? Build.MODEL : name,
                version == null ? "" : version,
                Build.VERSION.RELEASE);
    }

    // ---- the screen, on the main thread ----

    void shows(Main screen) {
        this.screen = screen;
        if (!runs) screen.words(getString(R.string.no_engine), null);
        if (down != null) again();
        screen.draw();
    }

    void left(Main screen) {
        if (this.screen == screen) this.screen = null;
    }

    void front(boolean front) {
        this.front = front;
        // The person may have been away to give the phone a screen lock, or to take it off.
        if (front && runs) out.begin(keys::news);
        say(Line.of("shell_front").put("front", front).bytes());
    }

    /** One line of the shell's; null: there is none to be said. */
    void say(byte[] line) {
        if (runs && line != null) out.say(line, null);
    }

    /** One line of the page's. It has an entry of its own, which knows no word for a yes. */
    void page(byte[] line) {
        if (runs) Engine.page(line);
    }

    void go(Shown.What to) {
        shown.go(to);
        draw();
    }

    /** Back, one step; whether it was the shell's own. */
    boolean back() {
        long closed = shown.back();
        if (closed > 0) say(Line.of("shell_sheet").put("sheet", closed).put("press", "close").bytes());
        if (closed >= 0) draw();
        return closed >= 0;
    }

    void press(long number, String press) {
        if (!shown.press(number, press)) return;
        say(Line.of("shell_sheet").put("sheet", number).put("press", press).bytes());
        if (shown.open() == 0) draw();
    }

    /** What the person pasted. */
    void code(String text) {
        byte[] line = Line.code(text);
        if (line == null) toast(getString(R.string.no_code));
        say(line);
    }

    /** What the camera found: the text of a code, whosever it is, or null when there is no camera to be had. */
    void scanned(String text) {
        go(Shown.What.FORM);
        if (text == null) {
            toast(getString(R.string.no_camera));
        } else {
            code(text);
        }
    }

    private void draw() {
        if (asked != null && shown.open() != askedFor) {
            asked.cancel();
            asked = null;
        }
        if (screen != null) screen.draw();
    }

    private void toast(String text) {
        Toast.makeText(this, text, Toast.LENGTH_LONG).show();
    }

    // ---- what the engine calls, on its own thread ----

    @Override
    public void toPage(byte[] lines) {
        String text = new String(lines, StandardCharsets.UTF_8);
        main.post(
                () -> {
                    if (screen != null) screen.tell(text);
                });
    }

    @Override
    public void toShell(byte[] line) {
        try {
            JSONObject m = new JSONObject(new String(line, StandardCharsets.UTF_8));
            main.post(() -> heard(m));
        } catch (JSONException e) {
            // Without the fault itself: Android's reader puts the line it could not read into its words, and a line may
            // hold a sheet's rows or the digits, which are not for the log.
            Log.w("codearena", "a line that is none");
        }
    }

    @Override
    public void sign(long ask, String key, long sheet, byte[] text) {
        if (key.equals(Keys.WHO)) {
            own.execute(() -> keys.who(text, given(ask, key)));
            return;
        }
        if (!key.equals(Keys.YES) || !shown.take(sheet)) {
            Log.w("codearena", "a yes was asked for that nobody pressed");
            Engine.give(ask, null, "person");
            return;
        }
        main.post(
                () -> {
                    Main screen = this.screen;
                    if (screen == null || shown.open() != sheet) {
                        Engine.give(ask, null, "person");
                        return;
                    }
                    CancellationSignal cancel = new CancellationSignal();
                    asked = cancel;
                    askedFor = sheet;
                    own.execute(() -> keys.yes(screen, text, cancel, own, given(ask, key)));
                });
    }

    @Override
    public void wrap(long ask, boolean open, byte[] bytes) {
        own.execute(() -> keys.wrap(open, bytes, given(ask, null)));
    }

    /** Gives the engine what the keystore gave, and makes a key anew that is gone. Called on the shell's thread. */
    private Keys.Given given(long ask, String key) {
        return (bytes, why) -> {
            Engine.give(ask, bytes, why);
            if (bytes != null) Arrays.fill(bytes, (byte) 0);
            if (key != null && "gone".equals(why)) {
                keys.drop(key);
                out.begin(keys::line);
            }
        };
    }

    // ---- the engine's lines for the shell, on the main thread ----

    private void heard(JSONObject m) {
        String type = m.optString("type");
        switch (type) {
            case "show_screen":
                screen(m.optString("what"));
                break;
            case "show_sheet":
                sheet(m);
                break;
            case "show_sheet_end":
                if (shown.end(m.optLong("sheet"))) draw();
                break;
            case "show_pairing":
                pairing = m;
                go(Shown.What.DIGITS);
                break;
            case "show_notice":
                notice = m.isNull("text") ? null : m.optString("text");
                notice();
                if (notice != null && screen != null) screen.askForNotices();
                break;
            case "show_fault":
                if (m.optBoolean("down")) {
                    down = word(m, "text");
                    if (screen != null) again();
                } else {
                    toast(word(m, "text"));
                    begun();
                }
                break;
            default:
                // Those that have no screen yet are said as words.
                if (!word(m, "text").isEmpty()) toast(word(m, "text"));
        }
    }

    /** A line's words by their name; none for what is not there. Android's own reader gives "null" for a null. */
    static String word(JSONObject m, String name) {
        return m.isNull(name) ? "" : m.optString(name);
    }

    /** The page asked for one of the shell's screens: a sheet that is open is closed by it, and the engine is told. */
    private void screen(String what) {
        if (shown.open() != 0 && (what.equals("pair") || what.equals("page"))) back();
        if (what.equals("pair")) {
            go(Shown.What.FORM);
        } else if (what.equals("page")) {
            go(Shown.What.NOTHING);
        } else {
            toast(getString(R.string.not_yet));
        }
    }

    private void sheet(JSONObject m) {
        long number = m.optLong("sheet");
        if (!m.optString("kind").equals("pair")) {
            // A question has no sheet here yet: what is not drawn is not open, and nothing can be allowed on it.
            toast(getString(R.string.not_yet));
            say(Line.of("shell_sheet").put("sheet", number).put("press", "close").bytes());
            return;
        }
        sheet = m;
        shown.sheet(number, false);
        draw();
    }

    void notice() {
        notices.lasting(notice);
    }

    /** The engine's parts began anew and know nothing of what was said to those before them. */
    private void begun() {
        out.begin(keys::line);
        say(Line.of("shell_front").put("front", front).bytes());
    }

    private void again() {
        screen.words(
                down,
                () -> {
                    down = null;
                    say(Line.of("shell_again").bytes());
                    begun();
                });
    }
}
