package codearena.shell;

import android.annotation.SuppressLint;
import android.app.Activity;
import android.graphics.Insets;
import android.net.Uri;
import android.os.Bundle;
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
import java.io.ByteArrayInputStream;
import java.io.IOException;
import java.io.InputStream;
import java.nio.charset.StandardCharsets;
import java.util.Collections;
import java.util.Map;

/** The one screen with the page in it. */
public final class Main extends Activity {
    private WebView web;

    /** The shell's end of the channel the page's lines go over; null until the page is loaded. */
    private WebMessagePort port;

    @Override
    @SuppressLint("SetJavaScriptEnabled") // The page is the app's own files and nothing else (Page, below).
    protected void onCreate(Bundle saved) {
        super.onCreate(saved);
        web = new WebView(this);
        WebSettings settings = web.getSettings();
        settings.setJavaScriptEnabled(true);
        settings.setAllowFileAccess(false);
        settings.setAllowContentAccess(false);
        web.setWebViewClient(new Page());
        FrameLayout frame = new FrameLayout(this);
        frame.addView(web);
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
        ((App) getApplication()).shows(this);
        web.loadUrl(Files.START);
    }

    @Override
    protected void onStart() {
        super.onStart();
        front(true);
    }

    @Override
    protected void onStop() {
        front(false);
        super.onStop();
    }

    @Override
    protected void onDestroy() {
        ((App) getApplication()).left(this);
        web.destroy();
        super.onDestroy();
    }

    private static void front(boolean front) {
        String line = "{\"type\":\"shell_front\",\"front\":" + front + "}";
        Engine.shell(line.getBytes(StandardCharsets.UTF_8), null);
    }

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
                        if (line != null) Engine.page(line.getBytes(StandardCharsets.UTF_8));
                    }
                });
        port = ends[0];
        WebMessage first = new WebMessage("port", new WebMessagePort[] {ends[1]});
        web.postWebMessage(first, Uri.parse(Files.ORIGIN));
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
            Map<String, String> headers = Collections.singletonMap("Cache-Control", "no-store");
            return new WebResourceResponse(Files.type(name), "utf-8", status, words, headers, body);
        }

        /** The page goes nowhere else, and no link of a chat's text opens in its place. */
        @Override
        public boolean shouldOverrideUrlLoading(WebView view, WebResourceRequest request) {
            return true;
        }

        @Override
        public void onPageFinished(WebView view, String url) {
            if (url.equals(Files.START)) connect();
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
