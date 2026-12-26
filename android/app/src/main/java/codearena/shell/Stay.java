package codearena.shell;

import android.app.Service;
import android.content.Intent;
import android.content.pm.ServiceInfo;
import android.os.Handler;
import android.os.IBinder;
import android.os.PowerManager;
import android.util.Log;

/**
 * Keeps the app running behind other apps while a run is watched or an answer comes (show_notice), with the lasting
 * notice Android wants for that. It does nothing itself: the engine has the line. Six hours at most, which is Android's
 * own limit for this kind from 15 on.
 */
public final class Stay extends Service {
    static final String WIPED = "wiped";

    private static final long MOST = 6 * 60 * 60 * 1000L;

    private App app;
    private Handler main;

    /** The line is kept up by a word every few seconds: the phone must not fall asleep between them. */
    private PowerManager.WakeLock awake;

    @Override
    public void onCreate() {
        super.onCreate();
        app = (App) getApplication();
        main = new Handler(getMainLooper());
        awake = getSystemService(PowerManager.class).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "codearena:runs");
        awake.setReferenceCounted(false);
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int id) {
        if (intent != null && WIPED.equals(intent.getAction())) {
            ends();
            return START_NOT_STICKY;
        }
        try {
            startForeground(Notices.LASTING, Notices.lasting(this), ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC);
        } catch (RuntimeException e) {
            // Behind another app meanwhile, or the six hours of this day are used up.
            Log.w("codearena", "Android does not let the app go on behind others", e);
            ends();
            return START_NOT_STICKY;
        }
        awake.acquire(MOST);
        main.removeCallbacksAndMessages(null);
        main.postDelayed(this::ends, MOST);
        app.stays(this);
        return START_NOT_STICKY;
    }

    /** Android 15 and later: the time for this is over, and the service must be gone in seconds. */
    @Override
    public void onTimeout(int id, int kind) {
        ends();
    }

    /** Android or the person ended it, and not the engine, which is told. */
    void ends() {
        app.watchEnded();
        app.stays(null);
        stopSelf();
    }

    @Override
    public void onDestroy() {
        main.removeCallbacksAndMessages(null);
        if (awake.isHeld()) awake.release();
        app.stays(null);
        super.onDestroy();
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }
}
