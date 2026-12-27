package codearena.shell;

import android.text.InputType;
import android.view.Gravity;
import android.view.View;
import android.widget.Button;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.TextView;

/**
 * Signing in to Arena: its address with name and password, or with a key made there; the second factor's code; the look
 * at a certificate nobody here knows. What is typed as a secret goes from its field to the engine and nowhere else.
 */
final class Forms extends Parts {
    private static final int PLAIN = InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS;

    private final SignIn at;

    Forms(Main screen, App app) {
        super(screen, app);
        at = app.signin;
    }

    View draw() {
        switch (at.step) {
            case WORKING:
                return working();
            case CODE:
                return code();
            case CA:
                return certificate();
            case DONE:
                return done();
            default:
                return form();
        }
    }

    private View form() {
        LinearLayout in = body();
        if (at.text.isEmpty()) {
            muted(in, say(at.pasted ? R.string.arena_key_how : R.string.arena_how), 13);
        } else if (at.failed) {
            fails(in, at.text);
        } else {
            speaks(note(in, at.text));
        }
        Connect connect = new Connect(screen, app, at.way, () -> at.url, false);
        EditText url =
                field(
                        in,
                        R.id.arena_url,
                        R.string.arena_url,
                        at.url,
                        InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_URI,
                        typed -> {
                            if (typed.trim().equals(at.url)) return;
                            at.types(typed.trim());
                            connect.typed();
                        });
        url.setHint(R.string.arena_url_sample);
        connect.under(in, url);
        connect.fold(in);
        EditText secret;
        if (at.pasted) {
            secret = secret(in, R.id.arena_key, R.string.arena_key);
            if (at.emptied) speaks(note(in, say(R.string.arena_key_gone)));
        } else {
            field(in, R.id.arena_user, R.string.arena_user, at.user, PLAIN, typed -> at.user = typed.trim());
            secret = secret(in, R.id.arena_password, R.string.arena_password);
            if (at.emptied) speaks(note(in, say(R.string.arena_password_gone)));
            int number = InputType.TYPE_CLASS_NUMBER | InputType.TYPE_NUMBER_FLAG_DECIMAL;
            TextView budget =
                    field(
                            in,
                            R.id.arena_budget,
                            R.string.arena_budget,
                            say(R.string.arena_budget_before),
                            say(R.string.arena_budget_after),
                            at.budget,
                            number,
                            typed -> at.budget = typed);
            budget.setContentDescription(say(R.string.arena_budget_said));
        }
        Button go =
                button(
                        in,
                        R.string.sign_in,
                        Look.MAIN,
                        v -> {
                            // The secret stays in its field until all beside it can be said.
                            if (connect.isRightOrShown()) app.signIn(taken(secret, at.pasted));
                        });
        go.setId(R.id.arena_go);
        over(go, 24);
        Button other =
                button(
                        in,
                        at.pasted ? R.string.arena_with_password : R.string.arena_with_key,
                        Look.FLAT,
                        v -> {
                            at.pasted = !at.pasted;
                            at.emptied = false;
                            screen.draw();
                        });
        over(other, 8);
        screen.connect = connect;
        return frame(bar(R.string.arena_title, false), in, null);
    }

    private View working() {
        LinearLayout in = body();
        in.setGravity(Gravity.CENTER);
        ring(in, 28);
        middle(speaks(title(in, say(R.string.arena_working))), 16);
        String name = at.way.name.isEmpty() ? at.url : at.way.name;
        if (!name.isEmpty()) middle(muted(in, Signs.seen(name), 16), 4);
        if (!at.way.address.isEmpty()) {
            TextView address = muted(in, at.way.address, 14);
            mono(address, 14);
            middle(address, 4);
        }
        Foot foot = foot(false);
        button(foot.buttons, R.string.close, Look.SECOND, v -> app.back());
        return frame(bar(R.string.arena_title, true), in, foot);
    }

    private View code() {
        LinearLayout in = body();
        title(in, say(R.string.arena_code_title));
        over(speaks(text(in, at.text)), 4);
        // Shown while it is typed: it is good for half a minute, and a recovery code is long.
        int type = PLAIN | InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD;
        EditText code = field(in, R.id.arena_code, R.string.arena_code, "", type, null);
        mono(code, 16);
        Button go = button(in, R.string.go_on, Look.MAIN, v -> app.signInCode(taken(code, true)));
        go.setId(R.id.arena_go);
        over(go, 24);
        return frame(bar(R.string.arena_title, true), in, null);
    }

    /** Nothing was sent yet. Yes and no are two presses, neither of them the easy one, and leaving is a no. */
    private View certificate() {
        LinearLayout in = body();
        title(in, say(R.string.ca_title));
        over(whole(muted(in, Signs.seen(at.text), 14), false), 4);
        LinearLayout card = card(in);
        LinearLayout number = fact(card, at.ca ? R.string.ca_number : R.string.ca_number_own);
        number(number, at.sha256).setId(R.id.ca_number);
        if (!at.name.isEmpty()) whole(fact(card, R.string.ca_name), at.name, false);
        note(in, say(R.string.ca_how));
        Foot foot = foot(true);
        button(foot.buttons, R.string.ca_no, Look.SECOND, v -> app.trusts(false));
        Button yes = button(foot.buttons, R.string.ca_yes, Look.SECOND, v -> app.trusts(true));
        yes.setId(R.id.ca_yes);
        uncovered(yes, foot);
        return frame(bar(R.string.arena_title, true), in, foot);
    }

    private View done() {
        LinearLayout in = body();
        in.setGravity(Gravity.CENTER);
        ended(in, Icon.CHECK, R.color.ok);
        speaks(large(in, say(R.string.arena_done), 22));
        if (!at.text.isEmpty()) middle(text(in, at.text), 8);
        Foot foot = foot(false);
        button(foot.buttons, R.string.done, Look.MAIN, v -> app.back()).setId(R.id.arena_go);
        return frame(null, in, foot, R.color.editor);
    }
}
