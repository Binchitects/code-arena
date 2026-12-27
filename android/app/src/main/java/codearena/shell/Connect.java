package codearena.shell;

import android.text.InputType;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.widget.Button;
import android.widget.EditText;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.TextView;
import java.text.DateFormat;
import java.util.Date;
import java.util.function.Supplier;

/**
 * "Connection": the names Arena's certificate has to be for, the IP address and the certificate. It stands in the form
 * of the sign-in, closed until it is wanted, and in the settings. What changes in it while it stands there is drawn into
 * it (update), so that nothing the person has typed around it is lost.
 */
final class Connect extends Parts {
    /** After the last key of Arena's address the engine is asked for its names. */
    private static final long SOON = 600;

    private final Way way;
    private final Supplier<String> url;
    private final boolean settings;
    private final Runnable asks = this::asks;

    private TextView names;
    private View told;
    private TextView help;
    private EditText address;
    private Fault wrong;
    private LinearLayout cert;

    /** What the certificate's part shows now. */
    private String shown;

    /** Of the fold; null in the settings. */
    private LinearLayout parts;

    private View head;
    private TextView line;
    private ImageView sign;
    private ImageView chevron;

    /** Arena's own address, where it can be changed; else null. */
    private EditText above;

    private Fault why;
    private Button moves;

    /** url: Arena's address as it stands there now. */
    Connect(Main screen, App app, Way way, Supplier<String> url, boolean settings) {
        super(screen, app);
        this.way = way;
        this.url = url;
        this.settings = settings;
    }

    // ---- under Arena's own address ----

    /** What is wrong with it, and the way out for an IP address that stands where the name belongs. */
    void under(LinearLayout in, EditText above) {
        this.above = above;
        why = fault(in, above);
        moves = button(in, "", Look.SECOND, v -> moves());
        moves.setVisibility(View.GONE);
        over(moves, 8);
        above.setOnFocusChangeListener(
                (view, has) -> {
                    if (has) return;
                    asks();
                    update();
                });
    }

    /** Another key of it. */
    void typed() {
        above.removeCallbacks(asks);
        above.postDelayed(asks, SOON);
        update();
    }

    private void asks() {
        app.asks(url.get());
    }

    /** The IP address goes where it belongs; the person writes the name in its place. */
    private void moves() {
        String number = way.number;
        String[] rest = Way.nameless(url.get());
        String nameless = rest[0] + rest[1];
        above.setText(nameless);
        way.types(number);
        opens(true);
        above.requestFocus();
        above.setSelection(Math.min(rest[0].length(), above.length()));
        update();
    }

    // ---- the fold ----

    void fold(LinearLayout in) {
        LinearLayout all = column();
        all.setBackground(shape(R.color.panel, R.color.edge, 10));
        in.addView(all);
        over(all, 16);
        LinearLayout head = new LinearLayout(screen);
        head.setId(R.id.connection);
        head.setGravity(Gravity.CENTER_VERTICAL);
        head.setMinimumHeight(dp(60));
        head.setPaddingRelative(dp(14), dp(12), dp(14), dp(12));
        head.setBackground(plain(10));
        head.setDefaultFocusHighlightEnabled(false);
        head.setFocusable(true);
        head.setOnClickListener(v -> opens(!way.open));
        acts(head, Button.class);
        all.addView(head);
        this.head = head;
        sign = icon(head, Icon.PLUG, 20, R.color.muted);
        ((LinearLayout.LayoutParams) sign.getLayoutParams()).setMarginEnd(dp(12));
        LinearLayout words = column();
        head.addView(words, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1));
        words(words, say(R.string.connection), 16, BOLD, R.color.text, 1.35f);
        line = muted(words, "", 13);
        chevron = icon(head, Icon.DOWN, 18, R.color.muted);
        ((LinearLayout.LayoutParams) chevron.getLayoutParams()).setMarginStart(dp(12));
        parts = column();
        all.addView(parts);
        divider(parts, 0);
        LinearLayout inner = column();
        inner.setPaddingRelative(dp(14), 0, dp(14), dp(14));
        parts.addView(inner);
        parts(inner);
        opens(way.open);
    }

    private void opens(boolean open) {
        way.open = open;
        if (parts == null) return;
        parts.setVisibility(open ? View.VISIBLE : View.GONE);
        chevron.setImageDrawable(new Icon(screen, open ? Icon.UP : Icon.DOWN, dp(18), colour(R.color.muted)));
        head.setStateDescription(say(open ? R.string.opened : R.string.closed));
        if (open) asks();
    }

    // ---- its three parts ----

    void parts(LinearLayout in) {
        label(in, R.string.names, 14);
        LinearLayout told = new LinearLayout(screen);
        told.setGravity(Gravity.CENTER_VERTICAL);
        told.setMinimumHeight(dp(44));
        told.setPaddingRelative(dp(14), dp(8), dp(14), dp(8));
        told.setBackground(shape(R.color.code, 0, 8));
        in.addView(told);
        over(told, 6);
        this.told = told;
        ImageView globe = icon(told, Icon.GLOBE, 18, R.color.muted);
        ((LinearLayout.LayoutParams) globe.getLayoutParams()).setMarginEnd(dp(10));
        names = words(told, "", 14, NORMAL, R.color.text, 1.45f);
        mono(names, 14);
        names.setLayoutParams(new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1));
        help = muted(in, "", 13);
        over(help, 6);

        int type =
                InputType.TYPE_CLASS_TEXT
                        | InputType.TYPE_TEXT_VARIATION_URI
                        | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS;
        address = field(in, R.id.arena_address, R.string.arena_address, way.address, type, this::addressTyped);
        mono(address, 16);
        address.setHint(R.string.arena_address_sample);
        address.setOnFocusChangeListener(
                (view, has) -> {
                    if (!has) isRight();
                });
        wrong = fault(in, address);
        help(in, R.string.arena_address_help);

        label(in, R.string.cert, 16);
        help(in, R.string.cert_help);
        cert = column();
        in.addView(cert);
        shown = null;
        if (settings) asks();
        update();
    }

    private void addressTyped(String typed) {
        way.types(typed.trim());
        wrong.says("");
        update();
    }

    /** Whether the IP address is one, or none is there; else that is said, and shown. */
    boolean isRight() {
        boolean right = way.isRight();
        wrong.says(right ? "" : say(R.string.arena_address_wrong));
        return right;
    }

    /** For a press that needs it right: opened, and the caret put there. */
    boolean isRightOrShown() {
        if (isRight()) return true;
        opens(true);
        address.requestFocus();
        return false;
    }

    /** What there is now, into what stands there already. */
    void update() {
        if (why != null) {
            // While somebody still types a name it is none yet.
            boolean says = !way.number.isEmpty() || !above.hasFocus();
            why.says(says ? way.why : "");
            moves.setText(way.number.isEmpty() ? "" : screen.getString(R.string.move_number, way.number));
            moves.setVisibility(way.number.isEmpty() ? View.GONE : View.VISIBLE);
        }
        if (address == null) return;
        boolean named = !way.name.isEmpty();
        told.setVisibility(named ? View.VISIBLE : View.GONE);
        String both = way.name.equals(way.gateway) ? way.name : way.name + "\n" + way.gateway;
        names.setText(both);
        help.setText(named ? R.string.names_help : R.string.names_none);
        if (!address.getText().toString().trim().equals(way.address)) address.setText(way.address);
        if (line != null) {
            String all = Signs.seen(way.line());
            String from = way.from();
            boolean theirs = !from.isEmpty();
            if (theirs) all = screen.getString(R.string.connection_from, Signs.seen(from), all);
            line.setText(all.isEmpty() ? say(R.string.connection_none) : all);
            int colour = all.isEmpty() || theirs ? R.color.muted : R.color.link;
            sign.setImageDrawable(new Icon(screen, theirs ? Icon.REMOTE : Icon.PLUG, dp(20), colour(colour)));
        }
        String number = way.cert == null ? String.valueOf(way.isTheirs()) : way.cert.sha256;
        String now = String.join("\n", number, way.offer, way.brought(), way.refused, way.warns);
        if (now.equals(shown)) return;
        shown = now;
        cert.removeAllViews();
        certificate(cert);
    }

    // ---- the certificate ----

    private void certificate(LinearLayout in) {
        Cert there = way.cert;
        if (there != null) {
            DateFormat day = DateFormat.getDateInstance(DateFormat.MEDIUM);
            String until = day.format(new Date(there.until));
            String line = screen.getString(R.string.cert_until, until, Signs.brief(there.sha256));
            String name = there.name.isEmpty() ? say(R.string.cert) : Signs.seen(there.name);
            String brought = way.brought();
            kept(in, name, line, brought.isEmpty(), () -> app.facts(there));
            if (!brought.isEmpty()) {
                over(muted(in, screen.getString(R.string.cert_came_from, Signs.seen(brought)), 13), 6);
            }
        } else if (way.isTheirs()) {
            kept(in, screen.getString(R.string.cert_theirs, Signs.seen(way.offer)), "", false, null);
        } else {
            Twins both = new Twins(screen, dp(8));
            in.addView(both);
            over(both, 10);
            with(button(both, R.string.cert_file, Look.SECOND, v -> screen.picks()), Icon.FOLDER, Look.SECOND)
                    .setId(R.id.cert_file);
            with(button(both, R.string.cert_paste, Look.SECOND, v -> app.pastes()), Icon.PASTE, Look.SECOND)
                    .setId(R.id.cert_paste);
        }
        if (!way.offer.isEmpty() && !way.isTheirs()) {
            String offer = screen.getString(R.string.cert_use_theirs, Signs.seen(way.offer));
            button(in, offer, Look.FLAT, v -> app.usesTheirs());
        }
        if (!way.warns.isEmpty()) warns(in, way.warns);
        if (!way.refused.isEmpty()) fails(in, way.refused);
    }

    /**
     * One the person said yes to (mine), or their computer brought: only the first bears the sign of a yes. pressed:
     * shows what stands in it, or null.
     */
    private void kept(LinearLayout in, String name, String line, boolean mine, Runnable pressed) {
        LinearLayout all = new LinearLayout(screen);
        all.setGravity(Gravity.CENTER_VERTICAL);
        all.setMinimumHeight(dp(60));
        all.setPaddingRelative(0, 0, dp(6), 0);
        all.setBackground(shape(R.color.code, R.color.edge, 8));
        in.addView(all);
        over(all, 10);
        LinearLayout card = new LinearLayout(screen);
        card.setGravity(Gravity.CENTER_VERTICAL);
        card.setMinimumHeight(dp(60));
        card.setPaddingRelative(dp(14), dp(10), dp(8), dp(10));
        all.addView(card, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1));
        if (pressed != null) {
            card.setBackground(plain(8));
            card.setDefaultFocusHighlightEnabled(false);
            card.setFocusable(true);
            card.setOnClickListener(v -> pressed.run());
            acts(card, Button.class);
        }
        ImageView kind = icon(card, mine ? Icon.VERIFIED : Icon.REMOTE, 20, mine ? R.color.ok : R.color.muted);
        ((LinearLayout.LayoutParams) kind.getLayoutParams()).setMarginEnd(dp(12));
        LinearLayout words = column();
        card.addView(words, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1));
        words(words, name, 16, NORMAL, R.color.text, 1.35f);
        if (!line.isEmpty()) muted(words, line, 13);
        key(all, Icon.TRASH, R.string.cert_away, this::takesAway);
    }

    /** In the settings it is asked first, as an Arena that is used now may not be reached without it. */
    private void takesAway() {
        if (settings) {
            screen.sure(say(R.string.cert_away_sure), R.string.take_away, app::takesCertAway);
        } else {
            app.takesCertAway();
        }
    }
}
