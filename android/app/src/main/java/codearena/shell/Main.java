package codearena.shell;

import android.Manifest;
import android.annotation.SuppressLint;
import android.app.Activity;
import android.app.Dialog;
import android.content.ActivityNotFoundException;
import android.content.ContentResolver;
import android.content.Intent;
import android.content.pm.ActivityInfo;
import android.content.pm.PackageInfo;
import android.content.pm.PackageManager;
import android.content.res.Configuration;
import android.graphics.Bitmap;
import android.graphics.Insets;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.text.Editable;
import android.util.Log;
import android.view.View;
import android.view.Window;
import android.view.WindowInsets;
import android.view.WindowInsetsController;
import android.view.WindowManager;
import android.view.inputmethod.InputMethodManager;
import android.webkit.RenderProcessGoneDetail;
import android.webkit.WebMessage;
import android.webkit.WebMessagePort;
import android.webkit.WebResourceRequest;
import android.webkit.WebResourceResponse;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.window.OnBackInvokedDispatcher;
import java.io.ByteArrayInputStream;
import java.io.IOException;
import java.io.InputStream;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.HashMap;
import java.util.List;
import java.util.Map;

/** The one screen: the page, and over it what of the shell's own is shown (Front). */
public final class Main extends Activity {
    private static final int ASK_CAMERA = 1;
    private static final int ASK_NOTICES = 2;
    private static final int PICK = 3;

    /** A certificate has some two thousand bytes: one more than the engine takes is enough for it to say so. */
    private static final int MOST = 64 * 1024 + 1;

    /** What a person may have typed and nobody else holds: it goes from a screen into the same one drawn anew. */
    private static final int[] TYPED = {
        R.id.pair_code, R.id.arena_password, R.id.arena_key, R.id.arena_code, R.id.cert_text
    };

    /** Where a newer version of the app is given out: this address and never one that came from anywhere. */
    private static final String RELEASES = "https://github.com/Binchitects/code-arena/releases/latest";

    /**
     * What the walk in Android's emulator starts the try-out build with (scripts/android-emulator.py), so that there is
     * a picture of its screens of pairing and of signing in too. The app that is given out knows no such word.
     */
    private static final String PICTURES = "pictures";

    /** Android's emulator, by the name of its hardware: on no phone a screen with a secret can be pictured. */
    private static final String EMULATOR = "ranchu";

    private App app;
    private WebView web;

    /** A screen that shows a secret can be pictured all the same: the try-out build in the emulator, asked to. */
    private boolean pictured;

    /** All there is, behind Android's bars too. */
    private FrameLayout frame;

    /** The room over the page; empty while the page is what is shown. */
    private FrameLayout over;

    /** The shell's end of the channel the page's lines go over; null until the page is loaded. */
    private WebMessagePort port;

    /** The link or the shared words that opened the app, until the page is there to have them. */
    private final List<byte[]> brought = new ArrayList<>();

    /** What is drawn over the page, and for which of the shell's screens; null: nothing. */
    private View front;

    private Shown.What drawn;

    /** "Connection" of what is drawn, or null: Forms and Own put it here. */
    Connect connect;

    /**
     * The screen a certificate is looked at for, while it is: what was typed there, a password too, is still in it. And
     * whether it has to be drawn anew, as the phone was turned meanwhile.
     */
    private View kept;

    private Shown.What keptOf;
    private Connect keptConnect;
    private boolean stale;

    /** How the phone was held, how large its letters were and whether it was dark, when it was drawn. */
    private Configuration looked;

    /** The lock is what is drawn. */
    private boolean locked;

    /** The sheet of the question that is drawn, or null. */
    private Sheet sheet;

    private final List<Dialog> dialogs = new ArrayList<>();

    private boolean askedForNotices;

    @Override
    @SuppressLint("SetJavaScriptEnabled") // The page is the app's own files and nothing else (Page, below).
    protected void onCreate(Bundle saved) {
        super.onCreate(saved);
        app = (App) getApplication();
        web = new WebView(this);
        WebSettings settings = web.getSettings();
        settings.setJavaScriptEnabled(true);
        settings.setAllowFileAccess(false);
        settings.setAllowContentAccess(false);
        web.setWebViewClient(new Page());
        frame = new FrameLayout(this);
        frame.addView(web);
        over = new FrameLayout(this);
        frame.addView(over);
        // The app is drawn behind the system's bars and the keyboard: the page is kept clear of them.
        frame.setOnApplyWindowInsetsListener(
                (view, insets) -> {
                    int kinds =
                            WindowInsets.Type.systemBars()
                                    | WindowInsets.Type.displayCutout()
                                    | WindowInsets.Type.ime();
                    Insets in = insets.getInsets(kinds);
                    view.setPadding(in.left, in.top, in.right, in.bottom);
                    return WindowInsets.CONSUMED;
                });
        setContentView(frame);
        looked = new Configuration(getResources().getConfiguration());
        if (Build.VERSION.SDK_INT >= 33) {
            getOnBackInvokedDispatcher()
                    .registerOnBackInvokedCallback(OnBackInvokedDispatcher.PRIORITY_DEFAULT, this::back);
            // The picture among the recent apps would show a chat to whoever holds the phone, locked app or not.
            setRecentsScreenshotEnabled(false);
        }
        // First what the build itself says, which is no in every one but the try-out's (res/values/bools.xml).
        pictured = getResources().getBoolean(R.bool.pictures) && EMULATOR.equals(Build.HARDWARE) && asksForPictures();
        // A screen that is made anew was given its link before.
        if (saved == null) takes(getIntent());
        app.shows(this);
        PackageInfo view = WebView.getCurrentWebViewPackage();
        if (view != null && Files.tooOld(view.versionName)) app.tell(getString(R.string.old_web_view));
        web.loadUrl(Files.START);
    }

    /** The app was there already and a link, a notice, another app's words or its icon opened it. */
    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        takes(intent);
        if (port != null) hands();
    }

    /**
     * What an intent brings: a link, which opens a screen, or words for the box, which the person sends or not. Any app
     * can say either, and nothing else is taken from one.
     */
    private void takes(Intent intent) {
        // Opened again from the recent apps: it was taken then.
        if ((intent.getFlags() & Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY) != 0) return;
        byte[] line;
        if (Intent.ACTION_SEND.equals(intent.getAction())) {
            line = shared(intent);
            if (line == null) app.tell(getString(R.string.not_shared));
        } else {
            line = Line.link(intent.getDataString());
        }
        if (line == null) return;
        brought.add(line);
        app.makesRoom();
    }

    private boolean asksForPictures() {
        try {
            return getIntent().getBooleanExtra(PICTURES, false);
        } catch (RuntimeException e) {
            // Another app packs what it likes: what cannot be unpacked asks for nothing.
            return false;
        }
    }

    private static byte[] shared(Intent intent) {
        try {
            CharSequence words = intent.getCharSequenceExtra(Intent.EXTRA_TEXT);
            return words == null ? null : Line.shared(words.toString());
        } catch (RuntimeException e) {
            // Another app packs what it likes: what cannot be unpacked is not taken.
            return null;
        }
    }

    private void hands() {
        for (byte[] line : brought) app.say(line);
        brought.clear();
    }

    // ---- back: the shell's own screens, then the page's own way, then out of the app, which stays as it is ----

    private void back() {
        if (app.locked()) {
            // Nothing to go back to: what stands under the lock stays as it is.
            moveTaskToBack(true);
            return;
        }
        if (app.back()) return;
        if (web.canGoBack()) {
            web.goBack();
        } else {
            moveTaskToBack(true);
        }
    }

    /** Android 11 and 12 alone: later ones call what onCreate registers. */
    @Override
    @SuppressLint("GestureBackNavigation")
    @SuppressWarnings("deprecation")
    public void onBackPressed() {
        back();
    }

    // ---- the shell's own screens ----

    /** Draws what the app says is shown now. */
    void draw() {
        draw(false);
    }

    /** anew: also what stays as it is while the same is shown. */
    private void draw(boolean anew) {
        Shown.What what = app.shown.what();
        boolean secret = !app.locked() && app.shown.isSecret();
        locked = app.locked();
        // Nothing that was typed as a secret stays behind the lock: the form says why it is empty.
        if (locked && (empties(front) | empties(kept))) app.signin.emptied = true;
        boolean asks = !locked && app.shown.isQuestion();
        View next;
        // A question always begins at its top.
        View typed = !locked && what == drawn && what != Shown.What.SHEET ? front : null;
        boolean forCert = !locked && (what == Shown.What.PASTE || what == Shown.What.CERT);
        if (forCert && (drawn == Shown.What.ARENA || drawn == Shown.What.CONNECTION)) {
            kept = front;
            keptOf = drawn;
            keptConnect = connect;
            stale = false;
        }
        stale |= anew;
        connect = null;
        if (asks) {
            if (anew || sheet == null || !sheet.isOf(app.sheet)) sheet = new Sheet(this, app, sheet);
            next = sheet.draw(app.sheet);
        } else if (!locked && kept != null && what == Shown.What.ARENA && what == keptOf && !stale) {
            // Only here a password stands in it.
            sheet = null;
            next = kept;
            connect = keptConnect;
            connect();
        } else {
            sheet = null;
            next = locked ? new Front(this, app).locked() : new Front(this, app).draw();
            if (!locked && kept != null && what == keptOf) typed = kept;
        }
        if (!forCert) {
            kept = null;
            keptConnect = null;
        }
        guard(secret, asks || secret);
        if (next != front) {
            // The same screen with something changed in it stays where the person had scrolled it to.
            View from = typed == null ? null : typed.findViewById(R.id.scroll);
            // What came of a try stands at the top.
            boolean tried = what == Shown.What.CONNECTION && app.tried != null && !anew;
            int at = from == null || tried ? 0 : from.getScrollY();
            if (typed != null && next != null) carries(typed, next);
            getSystemService(InputMethodManager.class).hideSoftInputFromWindow(over.getWindowToken(), 0);
            over.removeAllViews();
            front = next;
            if (next != null) over.addView(next);
            View scroll = next == null ? null : next.findViewById(R.id.scroll);
            if (at > 0 && scroll != null) scroll.post(() -> scroll.scrollTo(0, at));
        }
        bars();
        drawn = locked ? null : what;
        // Out of sight it takes no touch and no reader reads it.
        web.setVisibility(next == null ? View.VISIBLE : View.INVISIBLE);
    }

    /** What the kept screen was drawn from is another now: gone back to, it is drawn anew, with what was typed. */
    void stales() {
        stale = true;
    }

    boolean isLocked() {
        return locked;
    }

    /** What was typed as a secret is taken out of a screen, or of none; whether a password or a key for Arena was. */
    private static boolean empties(View from) {
        boolean was = false;
        for (int id : TYPED) {
            EditText field = from == null ? null : from.findViewById(id);
            if (field == null) continue;
            was |= field.length() > 0 && (id == R.id.arena_password || id == R.id.arena_key);
            field.getText().clear();
        }
        return was;
    }

    /** What was typed into a screen, a password too, goes into the same one drawn anew, and stays nowhere else. */
    private static void carries(View from, View to) {
        for (int id : TYPED) {
            EditText was = from.findViewById(id);
            EditText is = to.findViewById(id);
            if (was == null || is == null || was == is) continue;
            Editable typed = was.getText();
            if (is.length() == 0) is.setText(typed);
            typed.clear();
        }
    }

    /** "Connection" is given what is known by now, where it stands: nothing around it is drawn anew. */
    void connect() {
        if (connect != null) connect.update();
    }

    /** Behind Android's bars is the colour of what they lie against, and their signs are seen on it. */
    @SuppressWarnings("deprecation") // The two colours: from Android 15 on the bars have none, and the frame's is seen.
    void bars() {
        // A screen with no bar of its own says its colour (Parts.frame); of the page's only the first one has none.
        Object ground = front == null ? null : front.getTag();
        int alone = front == null && app.isBare() ? R.color.editor : R.color.chrome;
        int colour = getColor(ground instanceof Integer ? (Integer) ground : alone);
        // What is seen of the page before it has drawn itself is not white.
        web.setBackgroundColor(getColor(app.isBare() ? R.color.editor : R.color.panel));
        frame.setBackgroundColor(colour);
        getWindow().setStatusBarColor(colour);
        getWindow().setNavigationBarColor(colour);
        WindowInsetsController bars = getWindow().getInsetsController();
        if (bars == null) return;
        int dark =
                WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS
                        | WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS;
        bars.setSystemBarsAppearance(isNight() ? 0 : dark, dark);
    }

    private boolean isNight() {
        int now = getResources().getConfiguration().uiMode & Configuration.UI_MODE_NIGHT_MASK;
        return now == Configuration.UI_MODE_NIGHT_YES;
    }

    /**
     * The phone was turned, or has larger letters, or is dark now. This screen is not made anew by it, as the page's
     * would be lost: what is drawn over the page is drawn anew here.
     */
    @Override
    public void onConfigurationChanged(Configuration now) {
        super.onConfigurationChanged(now);
        int other = now.diff(looked);
        looked = new Configuration(now);
        int seen =
                ActivityInfo.CONFIG_UI_MODE
                        | ActivityInfo.CONFIG_FONT_SCALE
                        | ActivityInfo.CONFIG_DENSITY
                        | ActivityInfo.CONFIG_ORIENTATION
                        | ActivityInfo.CONFIG_SCREEN_SIZE;
        if ((other & seen) == 0) return;
        if (!app.locked() && app.shown.what() == Shown.What.CAMERA) {
            // It lays itself out, and would be closed and opened again.
            bars();
            return;
        }
        draw(true);
    }

    /** secret: no picture of the screen can be made. alone: where Android can, no other app draws over it. */
    private void guard(boolean secret, boolean alone) {
        int flag = WindowManager.LayoutParams.FLAG_SECURE;
        getWindow().setFlags(secret && !pictured ? flag : 0, flag);
        if (Build.VERSION.SDK_INT >= 31) getWindow().setHideOverlayWindows(alone);
    }

    /** What the paired computer knows of its Arena, into the form as it stands: the person may be typing. */
    void fill(SignIn signin) {
        EditText url = over.findViewById(R.id.arena_url);
        if (url != null && url.length() == 0 && !signin.url.isEmpty()) url.setText(signin.url);
        connect();
    }

    /** Words the person must have seen; again: what "Start again" does, or null for words alone. */
    void words(String text, Runnable again) {
        shows(text, 0, again == null ? R.string.close : R.string.start_again, again, again == null);
    }

    /** Asks once more before something is done that cannot be taken back. */
    void sure(String text, int yes, Runnable done) {
        shows(text, R.string.cancel, yes, done, true);
    }

    /** no: the words of the button that does nothing, or 0 for none. done: null for nothing. */
    private void shows(String text, int no, int yes, Runnable done, boolean cancelable) {
        if (isFinishing() || isDestroyed()) return;
        Dialog dialog = new Dialog(this, R.style.Over);
        dialog.setContentView(new Front(this, app).asked(text, no, yes, done, dialog::dismiss));
        dialog.setCancelable(cancelable);
        Window window = dialog.getWindow();
        if (window != null) {
            window.addFlags(WindowManager.LayoutParams.FLAG_DIM_BEHIND);
            window.setDimAmount(isNight() ? 0.6f : 0.4f);
        }
        dialogs.add(dialog);
        dialog.setOnDismissListener(gone -> dialogs.remove(dialog));
        dialog.show();
    }

    /** A dialog stands over the lock too: with the app locked there is none. */
    void closeDialogs() {
        for (Dialog each : new ArrayList<>(dialogs)) each.dismiss();
        dialogs.clear();
    }

    /** The page of the newest version, in the browser. */
    void newerPage() {
        try {
            startActivity(new Intent(Intent.ACTION_VIEW, Uri.parse(RELEASES)));
        } catch (ActivityNotFoundException e) {
            words(RELEASES, null);
        }
    }

    // ---- a certificate out of a file ----

    /** Android's own list of files: the app is given the one that is chosen, once, and no leave for any other. */
    void picks() {
        Intent any = new Intent(Intent.ACTION_OPEN_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE).setType("*/*");
        try {
            startActivityForResult(any, PICK);
        } catch (ActivityNotFoundException e) {
            app.unread();
        }
    }

    @Override
    protected void onActivityResult(int code, int result, Intent data) {
        super.onActivityResult(code, result, data);
        Uri file = code == PICK && result == RESULT_OK && data != null ? data.getData() : null;
        if (file == null) return;
        ContentResolver files = getContentResolver();
        App app = this.app;
        // Where it lies may be far away: nothing waits for it.
        new Thread(
                        () -> {
                            byte[] bytes = bytes(files, file);
                            getMainExecutor()
                                    .execute(
                                            () -> {
                                                if (bytes == null) {
                                                    app.unread();
                                                } else {
                                                    app.read(bytes);
                                                }
                                            });
                        },
                        "file")
                .start();
    }

    /** What is in it, up to one byte more than is taken, or null. A private key may be in it by mistake. */
    private static byte[] bytes(ContentResolver files, Uri file) {
        byte[] room = new byte[MOST];
        try (InputStream in = files.openInputStream(file)) {
            if (in == null) return null;
            int all = 0;
            for (int n = 0; n >= 0 && all < MOST; n = in.read(room, all, MOST - all)) all += n;
            return Arrays.copyOf(room, all);
        } catch (IOException | RuntimeException e) {
            // Another app gives it, which may do as it likes. Its words are not for the log.
            Log.w("codearena", "a file could not be read");
            return null;
        } finally {
            Arrays.fill(room, (byte) 0);
        }
    }

    void camera() {
        if (checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED) {
            app.camera(true);
        } else {
            requestPermissions(new String[] {Manifest.permission.CAMERA}, ASK_CAMERA);
        }
    }

    /** Asked when there is a first notice to show, and once: Android 12 and older show it without. */
    void askForNotices() {
        if (Build.VERSION.SDK_INT < 33 || askedForNotices) return;
        askedForNotices = true;
        String may = Manifest.permission.POST_NOTIFICATIONS;
        if (checkSelfPermission(may) != PackageManager.PERMISSION_GRANTED) {
            requestPermissions(new String[] {may}, ASK_NOTICES);
        }
    }

    @Override
    public void onRequestPermissionsResult(int code, String[] names, int[] answers) {
        super.onRequestPermissionsResult(code, names, answers);
        boolean may = answers.length > 0 && answers[0] == PackageManager.PERMISSION_GRANTED;
        if (code == ASK_CAMERA) {
            app.camera(may);
        } else if (code == ASK_NOTICES && may) {
            app.mayNotify();
        }
    }

    @Override
    protected void onStart() {
        super.onStart();
        app.front(true);
    }

    @Override
    protected void onResume() {
        super.onResume();
        app.resumed();
    }

    @Override
    protected void onStop() {
        app.front(false);
        super.onStop();
    }

    @Override
    protected void onDestroy() {
        app.left(this);
        closeDialogs();
        ((FrameLayout) web.getParent()).removeView(web);
        web.destroy();
        super.onDestroy();
    }

    // ---- the page ----

    /** Lines of the engine's for the page. Before the page is there they are dropped: it asks for all when it is. */
    void tell(String lines) {
        if (port != null) port.postMessage(new WebMessage(lines));
    }

    /** A channel of its own for the page: its lines come in at Engine.page, which has no word for a yes. */
    private void opens() {
        WebMessagePort[] ends = web.createWebMessageChannel();
        ends[0].setWebMessageCallback(
                new WebMessagePort.WebMessageCallback() {
                    @Override
                    public void onMessage(WebMessagePort from, WebMessage message) {
                        String line = message.getData();
                        if (line != null) app.page(line.getBytes(StandardCharsets.UTF_8));
                    }
                });
        port = ends[0];
        WebMessage first = new WebMessage("port", new WebMessagePort[] {ends[1]});
        web.postWebMessage(first, Uri.parse(Files.ORIGIN));
        hands();
    }

    /** Gives the page its files out of the app, and to every other address an empty "not found". */
    private final class Page extends WebViewClient {
        @Override
        public WebResourceResponse shouldInterceptRequest(WebView view, WebResourceRequest request) {
            String asset = Files.asset(request.getUrl().toString());
            if (asset != null) {
                try {
                    InputStream file = getAssets().open(asset);
                    return answer(asset, 200, "OK", file);
                } catch (IOException e) {
                    // There is no such file.
                }
            }
            return answer("", 404, "Not Found", new ByteArrayInputStream(new byte[0]));
        }

        private WebResourceResponse answer(String name, int status, String words, InputStream body) {
            Map<String, String> headers = new HashMap<>();
            headers.put("Cache-Control", "no-store");
            headers.put("Content-Security-Policy", Files.POLICY);
            headers.put("X-Content-Type-Options", "nosniff");
            return new WebResourceResponse(Files.type(name), "utf-8", status, words, headers, body);
        }

        /** The page goes nowhere else, and no link of a chat's text opens in its place. */
        @Override
        public boolean shouldOverrideUrlLoading(WebView view, WebResourceRequest request) {
            return true;
        }

        /** Loaded, for the first time or anew: the channel of a page before this one leads nowhere. */
        @Override
        public void onPageStarted(WebView view, String url, Bitmap icon) {
            if (port != null) port.close();
            port = null;
        }

        /** Called for a leaf the page turned too: the channel is made once for each page that was loaded. */
        @Override
        public void onPageFinished(WebView view, String url) {
            if (port == null && Files.isPage(url)) opens();
        }

        /** The page's own process ended, for want of memory or by a fault: the screen is made anew. */
        @Override
        public boolean onRenderProcessGone(WebView view, RenderProcessGoneDetail detail) {
            port = null;
            recreate();
            return true;
        }
    }
}
