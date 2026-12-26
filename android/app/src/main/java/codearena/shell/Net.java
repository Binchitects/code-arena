package codearena.shell;

import android.content.Context;
import android.net.ConnectivityManager;
import android.net.Network;
import android.os.Handler;
import android.util.Log;
import java.util.function.Consumer;

/** Says when the phone's network is another one, or there is none: the engine then looks for the computer at once. */
final class Net extends ConnectivityManager.NetworkCallback {
    private final Consumer<Boolean> up;

    /** The one the app goes through now, or null. */
    private Network now;

    private Net(Network now, Consumer<Boolean> up) {
        this.now = now;
        this.up = up;
    }

    static void begin(Context app, Handler main, Consumer<Boolean> up) {
        ConnectivityManager networks = app.getSystemService(ConnectivityManager.class);
        try {
            networks.registerDefaultNetworkCallback(new Net(networks.getActiveNetwork(), up), main);
        } catch (RuntimeException e) {
            // The engine finds the computer again without it, only later.
            Log.w("codearena", "the network is not told", e);
        }
    }

    /** Said at the beginning too, of the one that is there. */
    @Override
    public void onAvailable(Network network) {
        boolean same = network.equals(now);
        now = network;
        if (!same) up.accept(true);
    }

    @Override
    public void onLost(Network network) {
        // The one before, late: there is another by now.
        if (!network.equals(now)) return;
        now = null;
        up.accept(false);
    }
}
