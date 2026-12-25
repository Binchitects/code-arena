package codearena.shell;

import android.app.Application;
import android.content.pm.PackageManager;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.provider.Settings;
import android.util.Log;
import android.widget.Toast;
import java.nio.charset.StandardCharsets;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

/** The app's process: starts the engine once and hands what it says to the screen that is there. */
public final class App extends Application implements Engine.Calls {
    private final Handler main = new Handler(Looper.getMainLooper());

    /** The screen that is there, or null. Read and written on the main thread alone. */
    private Main screen;

    @Override
    public void onCreate() {
        super.onCreate();
        try {
            Engine.start(setup().toString().getBytes(StandardCharsets.UTF_8), this);
        } catch (JSONException | IllegalStateException e) {
            Log.e("codearena", "the engine did not start", e);
            say(getString(R.string.no_engine));
        }
    }

    private JSONObject setup() throws JSONException {
        String name = Settings.Global.getString(getContentResolver(), Settings.Global.DEVICE_NAME);
        String version = "";
        try {
            version = getPackageManager().getPackageInfo(getPackageName(), 0).versionName;
        } catch (PackageManager.NameNotFoundException e) {
            Log.w("codearena", "this app's own version", e);
        }
        return new JSONObject()
                .put("folder", getNoBackupFilesDir().getAbsolutePath())
                .put(
                        "certs",
                        new JSONArray()
                                .put("/apex/com.android.conscrypt/cacerts")
                                .put("/system/etc/security/cacerts"))
                .put("name", name == null || name.isEmpty() ? Build.MODEL : name)
                .put("app", version)
                .put("android", Build.VERSION.RELEASE);
    }

    void shows(Main screen) {
        this.screen = screen;
    }

    void left(Main screen) {
        if (this.screen == screen) this.screen = null;
    }

    private void say(String text) {
        main.post(() -> Toast.makeText(this, text, Toast.LENGTH_LONG).show());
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

    /** There are no sheets, fields and screens of the shell's yet: what has words is shown as words. */
    @Override
    public void toShell(byte[] line) {
        String text;
        try {
            JSONObject m = new JSONObject(new String(line, StandardCharsets.UTF_8));
            boolean opens = "show_screen".equals(m.optString("type"));
            text = opens ? getString(R.string.not_yet) : m.optString("text");
        } catch (JSONException e) {
            return;
        }
        if (!text.isEmpty()) say(text);
    }

    /** There are no keys yet, so nothing is signed: a no. */
    @Override
    public void sign(long ask, String key, long sheet, byte[] text) {
        Engine.give(ask, null, "gone");
    }

    @Override
    public void wrap(long ask, boolean open, byte[] bytes) {
        Engine.give(ask, null, "gone");
    }
}
