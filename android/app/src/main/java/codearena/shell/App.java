package codearena.shell;

import android.app.Application;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.os.Build;
import android.os.CancellationSignal;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.provider.Settings;
import android.util.Log;
import android.widget.Toast;
import java.io.File;
import java.math.BigDecimal;
import java.nio.charset.StandardCharsets;
import java.util.Arrays;
import java.util.concurrent.Executor;
import java.util.concurrent.Executors;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

/**
 * The app's process: starts the engine once, holds what of the shell's own is shown, and hands both what they say to
 * each other. The screen may be made anew at any time; what is here stays.
 */
public final class App extends Application implements Engine.Calls {
    /** How long the app is kept running once nothing runs: the next answer of a queue comes in less. */
    private static final long LINGERS = 3000;

    private final Handler main = new Handler(Looper.getMainLooper());

    /** The shell's own thread: the keystore's work, and the lines for the engine in their order. */
    private final Executor own = Executors.newSingleThreadExecutor(work -> new Thread(work, "shell"));

    private final Out out = new Out(own, Engine::shell);
    private Keys keys;

    /** Whether the engine runs. Without it nothing is said to it: its library may not even be there. */
    private volatile boolean runs;

    /** The screen that is there, or null. Written on the main thread alone, as all that follows. */
    private volatile Main screen;

    private boolean front;

    /** Whether the app is locked, and what of it the engine's parts were told. */
    private Away away;

    private boolean toldLocked;

    /** Android asks for the screen lock now; and it was asked for by itself since the app came to the front. */
    private boolean unlocking;

    private boolean offered;

    final Shown shown = new Shown();

    /** The sheet, the pairing and the settings, as the engine said them last. */
    JSONObject sheet = new JSONObject();

    JSONObject pairing = new JSONObject();
    JSONObject settings = new JSONObject();

    /** Nothing is set up yet: the page is its first screen, which stands for itself and has no bar (Main.bars). */
    private boolean bare;

    final SignIn signin = new SignIn();

    /** The way to the Arena that is signed in to, while it is changed in the settings; whether it is tried now. */
    Way connection = new Way();

    boolean trying;

    /** What came of the last try (show_connection), or null. */
    JSONObject tried;

    /** The certificate that is looked at; and the engine's words about one the person says yes or no to, else null. */
    Cert looked;

    JSONObject looks;

    /** The camera could not be used: said where the code is pasted. */
    boolean noCamera;

    /** What is being taken off this phone ("computer", "arena", "everything"), or nothing: empty. */
    String forgets = "";

    /** The version of the app that is out, or none: empty. Its page is Main's to know. */
    String newer = "";

    /** The fingerprint that is asked for now, and for which sheet. */
    private CancellationSignal asked;

    private long askedFor;

    /** Whether something runs that the lasting notice stands for, and the service that keeps the app running for it. */
    private boolean watched;

    private Stay stay;
    private final Runnable letGo =
            () -> {
                if (stay == null) return;
                // Not there any more from now on: what begins in this moment begins another one.
                stay.stopSelf();
                stay = null;
            };

    /** The words of a fault the engine did not come back from by itself, or null. */
    private String down;

    /** Words that came while nobody could read them, or none: empty. */
    private String later = "";

    @Override
    public void onCreate() {
        super.onCreate();
        keys = new Keys(this);
        Notices.begin(this);
        // How long the app was away nobody knows after a start. On a phone that holds nothing yet there is nothing to
        // guard.
        File folder = getNoBackupFilesDir();
        boolean holds = new File(folder, "paired.json").exists() || new File(folder, "arena.wrapped").exists();
        bare = !holds;
        away = new Away(holds && keys.locks());
        try {
            Engine.start(setup(), this);
            runs = true;
            out.begin(keys::line);
            // Said before anything can be opened: the engine takes the app for open until it hears this.
            tellLock();
            Net.begin(this, main, up -> say(Line.of("shell_network").put("up", up).bytes()));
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
        screen.draw();
        if (!runs) tell(getString(R.string.no_engine));
    }

    void left(Main screen) {
        if (this.screen == screen) this.screen = null;
    }

    void front(boolean front) {
        this.front = front;
        if (front) {
            away.returns(SystemClock.elapsedRealtime(), keys.locks());
            offered = false;
            unlocking = false;
            // The person may have been away to give the phone a screen lock, or to take it off.
            if (runs) out.begin(keys::news);
        } else {
            away.leaves(SystemClock.elapsedRealtime());
        }
        if (away.locked()) shown.lock();
        // First that the app is locked: nothing is opened for whoever holds the phone now.
        tellLock();
        tellFront();
        // A question's Allow counts its moment from when the person sees it: behind another app it sleeps (Sheet).
        if (screen != null && shown.isQuestion()) draw();
        if (!front || screen == null) return;
        if (away.locked()) screen.closeDialogs();
        // Drawn anew only for a reason: what somebody was typing stays.
        if (away.locked() != screen.isLocked() || shown.what() == Shown.What.SETTINGS) draw();
        waiting();
    }

    /** Whether the person looks at the app. */
    boolean isFront() {
        return front;
    }

    boolean isBare() {
        return bare;
    }

    private void tellFront() {
        say(Line.of("shell_front").put("front", front).bytes());
    }

    /** One line of the shell's; null: there is none to be said. */
    void say(byte[] line) {
        say(line, null);
    }

    /** secret goes beside the line and is overwritten, said or not. */
    private void say(byte[] line, byte[] secret) {
        if (runs && line != null) {
            out.say(line, secret);
        } else if (secret != null) {
            Arrays.fill(secret, (byte) 0);
        }
    }

    /** One line of the page's. It has an entry of its own, which knows no word for a yes. */
    void page(byte[] line) {
        if (runs) Engine.page(line);
    }

    /** Another of the shell's screens. */
    void go(Shown.What to) {
        notUsed();
        if (to != Shown.What.ARENA || !shown.isIn(to)) leaves();
        leavesDigits();
        if (to != Shown.What.FORM) noCamera = false;
        shown.go(to);
        draw();
    }

    /** Back, one step; whether it was the shell's own. */
    boolean back() {
        noCamera = false;
        if (shown.isForCert()) {
            notUsed();
            way().refused = "";
            shown.back();
            draw();
            return true;
        }
        leaves();
        leavesDigits();
        long closed = shown.back();
        if (closed > 0) say(Line.of("shell_sheet").put("sheet", closed).put("press", "close").bytes());
        if (closed >= 0) draw();
        return closed >= 0;
    }

    /** The digits closed end the pairing, and nothing more is shown of it. */
    private void leavesDigits() {
        if (shown.leavesPairing()) say(Line.of("shell_pairing_end").bytes());
    }

    /**
     * The screen of a sign-in, or of the way to Arena, is left: what goes on there is given up, and so is a certificate
     * that was chosen there. First one that is looked at is not trusted, as nobody said yes to it.
     */
    private void leaves() {
        notUsed();
        if (shown.isIn(Shown.What.CONNECTION)) {
            connection.leaves();
            trying = false;
            tried = null;
            say(Line.of("shell_signin_end").bytes());
        }
        if (!shown.isIn(Shown.What.ARENA)) return;
        if (signin.step == SignIn.Step.CA) say(trust(false));
        boolean went = signin.leaves();
        boolean chose = signin.way.leaves();
        if (went || chose) say(Line.of("shell_signin_end").bytes());
    }

    /** A link or another app's words opened the app: what only stands there makes room, what somebody is at does not. */
    void makesRoom() {
        Shown.What what = shown.what();
        if (what == Shown.What.SETTINGS || what == Shown.What.ABOUT || what == Shown.What.LICENCES) {
            go(Shown.What.NOTHING);
        }
    }

    void press(long number, String press) {
        if (!shown.press(number, press)) return;
        say(Line.of("shell_sheet").put("sheet", number).put("press", press).bytes());
        if (shown.open() == 0) draw();
    }

    /** What the person pasted. */
    void code(String text) {
        byte[] line = Line.code(text);
        if (line == null) {
            tell(getString(R.string.no_code));
            return;
        }
        if (isForgetting()) return;
        shown.code();
        say(line);
    }

    /** The camera is wanted; may: the person allows it. */
    void camera(boolean may) {
        noCamera = !may;
        go(may ? Shown.What.CAMERA : Shown.What.FORM);
    }

    /** What the camera found: the text of a code, whosever it is, or null when there is no camera to be had. */
    void scanned(String text) {
        noCamera = text == null;
        go(Shown.What.FORM);
        if (text != null) code(text);
    }

    private void draw() {
        if (asked != null && (shown.open() != askedFor || away.locked())) {
            asked.cancel();
            asked = null;
        }
        if (screen != null) screen.draw();
    }

    private void toast(String text) {
        Toast.makeText(this, text, Toast.LENGTH_LONG).show();
    }

    /** Words the person must have seen: at once when they look at the app, else when they are back. */
    void tell(String text) {
        if (text.isEmpty()) return;
        if (screen != null && front && !away.locked()) {
            screen.words(text, null);
        } else if (!later.contains(text)) {
            later = (later + "\n\n" + text).trim();
        }
    }

    /** What waited for the person, who is there again. */
    private void waiting() {
        if (screen == null || away.locked()) return;
        if (down != null) again();
        String text = later;
        later = "";
        tell(text);
    }

    // ---- the lock ----

    boolean locked() {
        return away.locked();
    }

    boolean hasLock() {
        return keys.locks();
    }

    private void tellLock() {
        if (away.locked() == toldLocked) return;
        toldLocked = away.locked();
        say(Line.of("shell_locked").put("locked", toldLocked).bytes());
    }

    /** The screen can ask the person now: once by itself, then by the button. */
    void resumed() {
        if (!away.locked() || offered) return;
        offered = true;
        unlock();
    }

    void unlock() {
        if (screen == null || unlocking) return;
        unlocking = true;
        keys.person(
                screen,
                them -> {
                    unlocking = false;
                    if (!them || !away.opens()) return;
                    tellLock();
                    draw();
                    waiting();
                });
    }

    // ---- signing in to Arena ----

    /** The sign-in from the settings, where the engine is asked for the form's words; the page's way is show_screen. */
    void arena() {
        signin.opens();
        go(Shown.What.ARENA);
        say(Line.of("shell_signin_form").bytes());
    }

    /** secret: the password, or the key. */
    void signIn(byte[] secret) {
        if (isForgetting()) {
            Arrays.fill(secret, (byte) 0);
            return;
        }
        BigDecimal dollars = Line.dollars(signin.budget);
        byte[] line =
                signin.pasted
                        ? Line.key(signin.url, signin.way.saidAddress(), signin.way.saidCert())
                        : dollars == null ? null : signinLine(dollars);
        if (line == null) {
            boolean limit = !signin.pasted && dollars == null;
            signin.refuses(getString(limit ? R.string.no_limit : R.string.too_long));
        } else if (runs) {
            signin.begins();
        }
        say(line, secret);
        draw();
    }

    private byte[] signinLine(BigDecimal dollars) {
        Way way = signin.way;
        return Line.signin(signin.url, way.saidAddress(), way.saidCert(), signin.user, dollars);
    }

    void signInCode(byte[] code) {
        if (code.length == 0) return;
        say(Line.of("shell_signin_code").bytes(), code);
        signin.begins();
        draw();
    }

    /** The person's word about the certificate that is shown. */
    void trusts(boolean yes) {
        if (signin.step != SignIn.Step.CA) return;
        say(trust(yes));
        signin.begins();
        draw();
    }

    private byte[] trust(boolean yes) {
        return Line.of("shell_ca").put("sha256", signin.sha256).put("trust", yes).bytes();
    }

    private void signin(JSONObject m) {
        String state = word(m, "state");
        String text = word(m, "text");
        if (signin.passes(state)) return;
        if (state.equals("ready") && text.isEmpty()) {
            signin.knows(word(m, "url"), word(m, "address"), cert(m), word(m, "from"), word(m, "offer"));
            if (signin.way.open && shown.isIn(Shown.What.ARENA)) asks(signin.url);
        }
        boolean other = signin.heard(state, text);
        if (shown.what() == Shown.What.ARENA) {
            if (other) {
                draw();
            } else if (screen != null) {
                screen.fill(signin);
            }
        } else {
            // A certificate is looked at over the form, which is kept as it stands: it is drawn anew when it is gone
            // back to, with the computer's words in it.
            if (shown.isIn(Shown.What.ARENA) && screen != null) screen.stales();
            if (state.equals("done") && text.isEmpty()) {
                tell(getString(R.string.arena_done));
            } else if (!state.equals("code")) {
                // Signed out, or a sign-in that ended after its screen was closed. A code nobody waits to type is
                // not asked for: the screen opened again asks for it.
                tell(text);
            }
        }
    }
    }

    private void certificate(JSONObject m) {
        if (signin.passes("ca")) return;
        signin.looks(word(m, "sha256"), word(m, "name"), !word(m, "kind").equals("own"), word(m, "text"));
        if (shown.what() == Shown.What.ARENA) {
            draw();
        } else {
            // Nobody looks: nobody can have compared it.
            trusts(false);
        }
    }

    // ---- "Connection": the IP address and the certificate, at the sign-in and in the settings ----

    /** The way that is changed now, or null. */
    Way way() {
        if (shown.isIn(Shown.What.ARENA)) return signin.way;
        return shown.isIn(Shown.What.CONNECTION) ? connection : null;
    }

    /** The Arena that is signed in to, as the settings show it; without a word when there is none. */
    JSONObject arenaNow() {
        JSONObject arena = settings.optJSONObject("arena");
        return arena == null ? new JSONObject() : arena;
    }

    /** From the settings. Signed out there is nothing to change yet: the sign-in opens with it in sight. */
    void connection() {
        if (settings.optJSONObject("arena") == null) {
            signin.way.open = true;
            arena();
            return;
        }
        connection = new Way();
        fills(connection, arenaNow());
        go(Shown.What.CONNECTION);
    }

    static void fills(Way way, JSONObject m) {
        way.knows(word(m, "address"), cert(m), word(m, "from"), word(m, "offer"));
    }

    /** The certificate in a line of the engine's, or null. */
    private static Cert cert(JSONObject m) {
        JSONObject cert = m.optJSONObject("cert");
        return cert == null ? null : certOf(cert);
    }

    private static Cert certOf(JSONObject m) {
        String kind = word(m, "kind");
        return new Cert(word(m, "sha256"), word(m, "name"), m.optLong("until"), kind, word(m, "der"), word(m, "from"));
    }

    /** The engine is asked for the names of that address, unless it was already. */
    void asks(String url) {
        Way way = way();
        if (way != null && way.asks(url)) say(Line.place(url));
    }

    private void names(JSONObject m) {
        Way way = way();
        if (way == null) return;
        String gateway = word(m, "gateway");
        String why = word(m, "text");
        if (way.names(word(m, "url"), word(m, "name"), gateway, word(m, "cert"), why, word(m, "number"))) connects();
    }

    /** What stands under "Connection" is another now. */
    private void connects() {
        if (screen != null) screen.connect();
    }

    void pastes() {
        if (way() != null) way().refused = "";
        if (shown.cert(Shown.What.PASTE)) draw();
    }

    /** What a file holds, or what was pasted: the engine reads it. A private key may be in it: it is overwritten. */
    void read(byte[] bytes) {
        if (way() == null) {
            Arrays.fill(bytes, (byte) 0);
            return;
        }
        boolean signsIn = shown.isIn(Shown.What.ARENA);
        say(Line.cert(signsIn ? signin.url : word(arenaNow(), "url")), bytes);
    }

    /** A file that could not be read. */
    void unread() {
        refuses(getString(R.string.cert_unread));
    }

    private void refuses(String why) {
        Way way = way();
        if (way == null) return;
        way.refused = why;
        if (shown.what() == Shown.What.PASTE) {
            draw();
        } else {
            connects();
        }
    }

    /** The engine's show_cert: what was read is shown before it counts for anything. */
    private void looks(JSONObject m) {
        if (word(m, "state").equals("refused")) {
            refuses(word(m, "text"));
            return;
        }
        if (!shown.cert(Shown.What.CERT)) {
            // Nobody waits for it any more.
            say(Line.certUse(word(m, "sha256"), false));
            return;
        }
        way().refused = "";
        looks = m;
        looked = certOf(m);
        draw();
    }

    /** What stands in the one that is there already. */
    void facts(Cert cert) {
        looks = null;
        looked = cert;
        if (shown.cert(Shown.What.CERT)) draw();
    }

    /** The person looked at it and says yes. */
    void uses() {
        Way way = way();
        if (way == null || looks == null) return;
        say(Line.certUse(looked.sha256, true));
        looks = null;
        way.uses(looked);
        // Held against Arena's names: a warning stands beside it from now on.
        way.again();
        asks(shown.isIn(Shown.What.ARENA) ? signin.url : word(arenaNow(), "url"));
        shown.back();
        draw();
    }

    private void notUsed() {
        if (looks != null) say(Line.certUse(looked.sha256, false));
        looks = null;
    }

    /** That one is over: another file. */
    void another() {
        back();
        if (screen != null) screen.picks();
    }

    void takesCertAway() {
        Way way = way();
        if (way == null) return;
        say(Line.of("shell_cert_none").bytes());
        way.takesAway();
        connects();
    }

    void usesTheirs() {
        Way way = way();
        if (way == null) return;
        way.usesTheirs();
        connects();
    }

    /** The way that stands there now is tried and kept; anyway: kept without a try. */
    void tries(boolean anyway) {
        if (!runs || trying) return;
        trying = true;
        tried = null;
        say(Line.connection(connection.saidAddress(), connection.saidCert(), anyway));
        draw();
    }

    private void connected(JSONObject m) {
        if (!trying) return;
        trying = false;
        tried = m;
        if (word(m, "state").equals("ok")) connection.counts();
        if (shown.what() == Shown.What.CONNECTION) draw();
    }

    // ---- the settings ----

    void setting(String name, boolean on) {
        say(Line.of("shell_setting").put("name", name).put("on", on).bytes());
    }

    /**
     * Taken off this phone: "computer" with its id, "arena" or "everything". The engine says the settings anew, and that
     * it is done: Arena is asked to take the phone's key back first, and may take its time.
     */
    void forget(String what, String id) {
        if (!runs || !forgets.isEmpty()) return;
        if (!what.equals("computer")) {
            signin.ends();
            signin.way.leaves();
        }
        forgets = what;
        say(Line.forget(what, id));
        draw();
    }

    /** The keystore's keys go last, as Arena's key is opened with one of them to be taken back there. */
    private void forgotten(String what) {
        if (what.equals("everything")) {
            own.execute(keys::forget);
            out.begin(keys::line);
            tell(getString(R.string.forgotten));
        }
        if (what.equals(forgets)) forgets = "";
        if (shown.what() == Shown.What.SETTINGS) draw();
    }

    /** What is connected or signed in to while everything goes would lose its keys with the rest: it waits. */
    private boolean isForgetting() {
        if (!forgets.equals("everything")) return false;
        tell(getString(R.string.forgets));
        return true;
    }

    // ---- what goes on behind other apps ----

    private void notice(boolean on) {
        watched = on;
        main.removeCallbacks(letGo);
        if (!on) {
            main.postDelayed(letGo, LINGERS);
            return;
        }
        if (stay == null) stands();
        if (watched && screen != null && front) screen.askForNotices();
    }

    /** The service with its notice; begun once more it only shows the notice again. */
    private void stands() {
        try {
            startService(new Intent(this, Stay.class));
        } catch (IllegalStateException | SecurityException e) {
            // Behind another app nothing may be begun: what runs goes on for as long as Android lets the app be.
            Log.w("codearena", "the app cannot go on behind others", e);
            watchEnded();
        }
    }

    /** The person allowed notices: the one that could not be shown before is. */
    void mayNotify() {
        if (watched) stands();
    }

    /** The service is there, or gone (null). */
    void stays(Stay stay) {
        this.stay = stay;
        if (stay != null && !watched) main.postDelayed(letGo, LINGERS);
    }

    /** Android, or the person, ended the lasting notice: nothing is watched any more. */
    void watchEnded() {
        if (!watched) return;
        watched = false;
        say(Line.of("shell_watch_ended").bytes());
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
        if (!key.equals(Keys.YES) || away.locked() || !shown.take(sheet)) {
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
                    String what = Signs.seen(word(this.sheet, "title"));
                    // Put away, the engine hears a no and draws the sheet anew.
                    own.execute(() -> keys.yes(screen, what, text, cancel, own, given(ask, key)));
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
        String type = word(m, "type");
        switch (type) {
            case "show_screen":
                screen(word(m, "what"));
                break;
            case "show_sheet":
                sheet(m);
                break;
            case "show_sheet_end":
                if (shown.end(m.optLong("sheet"))) draw();
                break;
            case "show_pairing":
                if (!shown.pairing(pairingOver(word(m, "state")))) break;
                pairing = m;
                draw();
                break;
            case "show_signin":
                signin(m);
                break;
            case "show_ca":
                certificate(m);
                break;
            case "show_place":
                names(m);
                break;
            case "show_cert":
                looks(m);
                break;
            case "show_connection":
                connected(m);
                break;
            case "show_notice":
                // Its words are the engine's, and stay here: the notice has its own (Notices).
                notice(!m.isNull("text"));
                break;
            case "show_settings":
                settings = m;
                // Said whenever a computer or Arena comes or goes, too.
                JSONArray computers = m.optJSONArray("computers");
                bare = m.isNull("arena") && (computers == null || computers.length() == 0);
                if (screen != null) screen.bars();
                if (shown.what() == Shown.What.SETTINGS || shown.what() == Shown.What.ABOUT) draw();
                if (shown.isIn(Shown.What.CONNECTION) && !connection.isChanged()) {
                    fills(connection, arenaNow());
                    connects();
                }
                break;
            case "show_forgotten":
                forgotten(word(m, "what"));
                break;
            case "show_newer":
                newer = word(m, "version");
                if (shown.what() == Shown.What.ABOUT) draw();
                if (front) toast(getString(R.string.newer, newer));
                break;
            case "show_fault":
                fault(m);
                break;
            default:
                Log.w("codearena", "a line this shell does not know");
        }
    }

    static boolean pairingOver(String state) {
        return state.equals("paired") || state.equals("failed");
    }

    /** A line's words by their name; none for what is not there. Android's own reader gives "null" for a null. */
    static String word(JSONObject m, String name) {
        return m.isNull(name) ? "" : m.optString(name);
    }

    /** The page asked for one of the shell's screens: a sheet that is open is closed by it, and the engine is told. */
    private void screen(String what) {
        if (shown.open() != 0) back();
        switch (what) {
            case "pair":
                go(Shown.What.FORM);
                break;
            case "arena":
                signin.opens();
                go(Shown.What.ARENA);
                break;
            case "settings":
                go(Shown.What.SETTINGS);
                break;
            case "about":
                go(Shown.What.ABOUT);
                break;
            case "page":
                go(Shown.What.NOTHING);
                break;
            default:
                Log.w("codearena", "a screen this shell does not have");
        }
    }

    private void sheet(JSONObject m) {
        Answer at = Answer.of(word(m, "state"));
        boolean question = !word(m, "kind").equals("pair");
        // One the person closed does not come back, and no sign-in and no pairing makes room for it.
        if (shown.isClosed(m.optLong("sheet"))) return;
        leaves();
        if (question) leavesDigits();
        // Title, rows and warning are what is asked, and what the person read. An answer on its way changes the state
        // and the line under the buttons at most.
        if (!shown.sheet(m.optLong("sheet"), question, Sheet.words(m), at.over)) return;
        sheet = m;
        if (asked != null && at != Answer.SIGNING) {
            // Answered elsewhere, or not to be answered any more, while the finger was asked for. The engine asks for it
            // first and says "signing" next: any other state said after that is another one.
            asked.cancel();
            asked = null;
        }
        draw();
    }

    /** The engine's parts ended by a fault of theirs: with them the open sheet, the pairing and the sign-in. */
    private void fault(JSONObject m) {
        shown.anew();
        signin.ends();
        signin.way.leaves();
        connection.leaves();
        looks = null;
        trying = false;
        forgets = "";
        watched = false;
        main.postDelayed(letGo, LINGERS);
        draw();
        if (m.optBoolean("down")) {
            down = word(m, "text");
            if (screen != null && front && !away.locked()) again();
        } else {
            tell(word(m, "text"));
            begun();
        }
    }

    /** The engine's parts began anew and know nothing of what was said to those before them. */
    private void begun() {
        out.begin(keys::line);
        // First that the app is locked, as in front().
        toldLocked = false;
        tellLock();
        tellFront();
    }

    private void again() {
        screen.closeDialogs();
        screen.words(
                down,
                () -> {
                    down = null;
                    say(Line.of("shell_again").bytes());
                    begun();
                });
    }
}
