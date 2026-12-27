package codearena.shell;

import android.content.Context;
import android.graphics.Canvas;
import android.graphics.ColorFilter;
import android.graphics.Paint;
import android.graphics.PixelFormat;
import android.graphics.Rect;
import android.graphics.Typeface;
import android.graphics.drawable.Drawable;
import android.util.Log;
import android.view.View;

/** A sign of the window's own icon font, as a picture. It says nothing by itself: a word stands beside it. */
final class Icon extends Drawable {
    static final String ADD = "\uea60";
    static final String BACK = "\uea9b";
    static final String CLOSE = "\uea76";
    static final String DOWN = "\ueab4";
    static final String UP = "\ueab7";
    static final String NEXT = "\ueab6";
    static final String CHECK = "\ueab2";
    static final String QUESTION = "\ueb32";
    static final String WARNING = "\uea6c";
    static final String ERROR = "\uea87";
    static final String INFO = "\uea74";
    static final String CAMERA = "\ueada";
    static final String PHONE = "\ueadb";
    static final String COMPUTER = "\uea7a";
    static final String SWAP = "\uebcb";
    static final String REMOTE = "\ueb3a";
    static final String CLOUD = "\uebaa";
    static final String PLUG = "\ueb2d";
    static final String GLOBE = "\ueb01";
    static final String FOLDER = "\ueaf7";
    static final String PASTE = "\ueac0";
    static final String VERIFIED = "\ueb77";
    static final String TRASH = "\uea81";
    static final String LOCK = "\uea75";
    static final String UNLOCK = "\ueb74";
    static final String KEY = "\ueb11";
    static final String SIGN_OUT = "\uea6e";
    static final String ACCOUNT = "\ueb99";
    static final String ARCHIVE = "\uea98";
    static final String SYNC = "\uea77";
    static final String LAW = "\ueb12";
    static final String OUTSIDE = "\ueb14";
    static final String NEWER = "\uebff";
    static final String SHIELD = "\ueb53";
    static final String GEAR = "\ueaf8";

    /** Put into the app by scripts/android-engine.sh. */
    private static final String FONT = "codicon.ttf";

    private static Typeface face;
    private static boolean looked;

    private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final String sign;
    private final int size;

    /** size: in pixels. */
    Icon(Context context, String sign, int size, int colour) {
        this.sign = sign;
        this.size = size;
        paint.setTypeface(face(context));
        paint.setTextSize(size);
        paint.setTextAlign(Paint.Align.CENTER);
        paint.setColor(colour);
    }

    /** Without the font the words stand alone: the lock and a question come up all the same. */
    private static synchronized Typeface face(Context context) {
        if (!looked) {
            looked = true;
            try {
                face = Typeface.createFromAsset(context.getAssets(), FONT);
            } catch (RuntimeException e) {
                Log.w("codearena", "the font of the signs", e);
            }
        }
        return face;
    }

    @Override
    public void draw(Canvas canvas) {
        if (paint.getTypeface() == null) return;
        Rect at = getBounds();
        float x = at.exactCenterX();
        float y = at.exactCenterY();
        canvas.save();
        if (isAutoMirrored() && getLayoutDirection() == View.LAYOUT_DIRECTION_RTL) canvas.scale(-1, 1, x, y);
        canvas.drawText(sign, x, y - (paint.ascent() + paint.descent()) / 2, paint);
        canvas.restore();
    }

    /** What points on or back points the other way where words run from right to left. */
    @Override
    public boolean isAutoMirrored() {
        return sign.equals(BACK) || sign.equals(NEXT);
    }

    @Override
    public int getIntrinsicWidth() {
        return size;
    }

    @Override
    public int getIntrinsicHeight() {
        return size;
    }

    @Override
    public void setAlpha(int alpha) {
        paint.setAlpha(alpha);
    }

    @Override
    public void setColorFilter(ColorFilter filter) {
        paint.setColorFilter(filter);
    }

    @Override
    @SuppressWarnings("deprecation")
    public int getOpacity() {
        return PixelFormat.TRANSLUCENT;
    }
}
