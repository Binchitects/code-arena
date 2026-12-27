package codearena.shell;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.Context;
import android.content.Intent;

/**
 * The one lasting notice, of the service that keeps the app running (Stay). Its words are these and never anybody's: a
 * locked screen may show them whatever Android is set to. A press on it opens the app and does nothing else.
 */
final class Notices {
    static final int LASTING = 1;
    private static final String RUNS = "runs";

    private Notices() {}

    /** Must be there before the first notice; made again it stays as the person set it. */
    static void begin(Context app) {
        app.getSystemService(NotificationManager.class)
                .createNotificationChannel(
                        new NotificationChannel(
                                RUNS, app.getString(R.string.runs), NotificationManager.IMPORTANCE_LOW));
    }

    static Notification lasting(Context app) {
        Intent open = new Intent(app, Main.class).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
        // Android lets the person wipe it away from 13 on: that ends what it stands for.
        Intent wiped = new Intent(app, Stay.class).setAction(Stay.WIPED);
        return new Notification.Builder(app, RUNS)
                .setSmallIcon(R.drawable.notice)
                .setColor(app.getColor(R.color.accent))
                .setContentTitle(app.getString(R.string.app_name))
                .setContentText(app.getString(R.string.runs_now))
                .setShowWhen(false)
                .setOngoing(true)
                .setVisibility(Notification.VISIBILITY_PUBLIC)
                .setContentIntent(PendingIntent.getActivity(app, 0, open, PendingIntent.FLAG_IMMUTABLE))
                .setDeleteIntent(PendingIntent.getService(app, 0, wiped, PendingIntent.FLAG_IMMUTABLE))
                .build();
    }
}
