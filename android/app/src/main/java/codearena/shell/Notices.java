package codearena.shell;

import android.annotation.SuppressLint;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.Context;
import android.content.Intent;

/**
 * The one lasting notice (show_notice). A press on it opens the app and does nothing else; a locked screen shows the
 * app's name and none of the words.
 */
final class Notices {
    private static final String RUNS = "runs";
    private static final int LASTING = 1;

    /** Nothing holds the app awake yet: a notice whose app was ended by Android must not stand for ever. */
    private static final long LONGEST = 10 * 60 * 1000;

    private final Context app;
    private final NotificationManager manager;

    Notices(Context app) {
        this.app = app;
        manager = app.getSystemService(NotificationManager.class);
        manager.createNotificationChannel(
                new NotificationChannel(RUNS, app.getString(R.string.runs), NotificationManager.IMPORTANCE_LOW));
        // One of an app that was ended before this one began.
        manager.cancel(LASTING);
    }

    /** text null: it ends. Without the person's leave Android shows none, and nothing else changes. */
    @SuppressLint("MissingPermission") // Main asks for it at the first notice (askForNotices).
    void lasting(String text) {
        if (text == null) {
            manager.cancel(LASTING);
            return;
        }
        PendingIntent opens =
                PendingIntent.getActivity(app, 0, new Intent(app, Main.class), PendingIntent.FLAG_IMMUTABLE);
        Notification locked = notice().build();
        manager.notify(
                LASTING,
                notice().setContentText(text)
                        .setContentIntent(opens)
                        .setOngoing(true)
                        .setTimeoutAfter(LONGEST)
                        .setVisibility(Notification.VISIBILITY_PRIVATE)
                        .setPublicVersion(locked)
                        .build());
    }

    private Notification.Builder notice() {
        return new Notification.Builder(app, RUNS)
                .setSmallIcon(R.drawable.notice)
                .setContentTitle(app.getString(R.string.app_name))
                .setShowWhen(false);
    }
}
