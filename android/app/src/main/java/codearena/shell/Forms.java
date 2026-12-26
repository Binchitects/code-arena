package codearena.shell;

import android.text.InputType;
import android.view.View;
import android.widget.Button;
import android.widget.EditText;
import android.widget.LinearLayout;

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
        LinearLayout in = column();
        title(in, say(R.string.arena_title));
        if (at.text.isEmpty()) {
            text(in, say(at.pasted ? R.string.arena_key_how : R.string.arena_how));
        } else {
            speaks(text(in, at.text));
        }
        int address = InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_URI;
        field(in, R.id.arena_url, R.string.arena_url, at.url, address, typed -> at.url = typed.trim());
        EditText secret;
        if (at.pasted) {
            secret = secret(in, R.id.arena_key, R.string.arena_key);
        } else {
            field(in, R.id.arena_user, R.string.arena_user, at.user, PLAIN, typed -> at.user = typed.trim());
            secret = secret(in, R.id.arena_password, R.string.arena_password);
            int number = InputType.TYPE_CLASS_NUMBER | InputType.TYPE_NUMBER_FLAG_DECIMAL;
            field(in, R.id.arena_budget, R.string.arena_budget, at.budget, number, typed -> at.budget = typed);
        }
        field(
                in,
                R.id.arena_address,
                R.string.arena_address,
                at.address,
                address,
                typed -> at.address = typed.trim());
        button(in, R.string.sign_in, v -> app.signIn(taken(secret, at.pasted))).setId(R.id.arena_go);
        button(
                in,
                at.pasted ? R.string.arena_with_password : R.string.arena_with_key,
                v -> {
                    at.pasted = !at.pasted;
                    screen.draw();
                });
        button(in, R.string.close, v -> app.back());
        return scrolls(in);
    }

    private View working() {
        LinearLayout in = column();
        speaks(title(in, say(R.string.arena_working)));
        button(in, R.string.close, v -> app.back());
        return scrolls(in);
    }

    private View code() {
        LinearLayout in = column();
        title(in, say(R.string.arena_code_title));
        speaks(text(in, at.text));
        // Shown while it is typed: it is good for half a minute, and a recovery code is long.
        int type = PLAIN | InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD;
        EditText code = field(in, R.id.arena_code, R.string.arena_code, "", type, null);
        button(in, R.string.go_on, v -> app.signInCode(taken(code, true))).setId(R.id.arena_go);
        button(in, R.string.close, v -> app.back());
        return scrolls(in);
    }

    /** Nothing was sent yet. Yes and no are two presses, and leaving is a no. */
    private View certificate() {
        LinearLayout in = column();
        title(in, say(R.string.ca_title));
        whole(in, at.text, false);
        text(in, say(R.string.ca_number));
        whole(in, Signs.number(at.sha256), true).setId(R.id.ca_number);
        if (!at.name.isEmpty()) {
            text(in, say(R.string.ca_name));
            whole(in, at.name, false);
        }
        text(in, say(R.string.ca_how));
        button(in, R.string.ca_no, v -> app.trusts(false));
        Button yes = button(in, R.string.ca_yes, v -> app.trusts(true));
        yes.setId(R.id.ca_yes);
        uncovered(yes);
        return scrolls(in);
    }

    private View done() {
        LinearLayout in = column();
        speaks(title(in, say(R.string.arena_done)));
        if (!at.text.isEmpty()) text(in, at.text);
        button(in, R.string.done, v -> app.back()).setId(R.id.arena_go);
        return scrolls(in);
    }
}
