package codearena.shell;

import android.Manifest;
import android.annotation.SuppressLint;
import android.app.Activity;
import android.app.AlertDialog;
import android.content.Intent;
import android.content.pm.PackageInfo;
import android.content.pm.PackageManager;
import android.graphics.Bitmap;
import android.graphics.Insets;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.view.View;
import android.view.WindowInsets;
import android.webkit.RenderProcessGoneDetail;
import android.webkit.WebMessage;
import android.webkit.WebMessagePort;
import android.webkit.WebResourceRequest;
import android.webkit.WebResourceResponse;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import android.widget.FrameLayout;
import android.window.OnBackInvokedDispatcher;
import java.io.ByteArrayInputStream;
import java.io.IOException;
import java.io.InputStream;
import java.nio.charset.StandardCharsets;
import java.util.HashMap;
import java.util.Map;

/** The one screen: the page, and over it what of the shell's own is shown (Front). */
public final class Main extends Activity {
    private static final int ASK_CAMERA = 1;
    private static final int ASK_NOTICES = 2;

    private App app;
    private WebView web;

    /** The room over the page; empty while the page is what is shown. */
    private FrameLayout over;

    /** The shell's end of the channel the page's lines go over; null until the page is loaded. */
    private WebMessagePort port;

    /** The link that opened the app, until the page is there to follow it. */
    private byte[] link;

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
        FrameLayout frame = new FrameLayout(this);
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
        if (Build.VERSION.SDK_INT >= 33) {
            getOnBackInvokedDispatcher()
                    .registerOnBackInvokedCallback(OnBackInvokedDispatcher.PRIORITY_DEFAULT, this::back);
        }
        // A screen that is made anew was given its link before.
        if (saved == null) link = Line.link(getIntent().getDataString());
        app.shows(this);
        PackageInfo view = WebView.getCurrentWebViewPackage();
        if (view != null && Files.tooOld(view.versionName)) words(getString(R.string.old_web_view), null);
        web.loadUrl(Files.START);
    }

    /** The app was there already and a link, a notice or its icon opened it. */
    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        link = Line.link(intent.getDataString());
        if (port != null) follow();
    }

    private void follow() {
        app.say(link);
        link = null;
    }

    // ---- back: the shell's own screens, then the page's own way, then out of the app, which stays as it is ----

    private void back() {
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
        View front = new Front(this, app).draw();
        over.removeAllViews();
        if (front != null) over.addView(front);
        // Out of sight it takes no touch and no reader reads it.
        web.setVisibility(front == null ? View.VISIBLE : View.INVISIBLE);
    }

    /** Words the person must have seen; again: what "Start again" does, or null for words alone. */
    void words(String text, Runnable again) {
        new AlertDialog.Builder(this)
                .setMessage(text)
                .setCancelable(again == null)
                .setPositiveButton(
                        again == null ? R.string.close : R.string.start_again,
                        (dialog, which) -> {
                            if (again != null) again.run();
                        })
                .show();
    }

    void camera() {
        if (checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED) {
            app.go(Shown.What.CAMERA);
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
            if (may) {
                app.go(Shown.What.CAMERA);
            } else {
                words(getString(R.string.no_camera), null);
            }
        } else if (code == ASK_NOTICES && may) {
            app.notice();
        }
    }

    @Override
    protected void onStart() {
        super.onStart();
        app.front(true);
    }

    @Override
    protected void onStop() {
        app.front(false);
        super.onStop();
    }

    @Override
    protected void onDestroy() {
        app.left(this);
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
    private void connect() {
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
        if (link != null) follow();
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
            if (port == null && Files.isPage(url)) connect();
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
