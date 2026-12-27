package codearena.shell;

import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.drawable.Drawable;
import android.text.style.ReplacementSpan;

/**
 * One digit on a key's cap. The text stays what it is, for whoever reads it: only its drawing is wider and higher.
 * ground: null for the blank between two groups, which is as wide and shows nothing.
 */
final class Cap extends ReplacementSpan {
    private final Drawable ground;
    private final int wide;
    private final int high;
    private final int gap;

    /** wide, high: of the cap; gap: what stays free on both its sides. */
    Cap(Drawable ground, int wide, int high, int gap) {
        this.ground = ground;
        this.wide = wide;
        this.high = high;
        this.gap = gap;
    }

    @Override
    public int getSize(Paint paint, CharSequence text, int start, int end, Paint.FontMetricsInt room) {
        if (room != null) {
            // The digit's own middle is the cap's.
            Paint.FontMetricsInt own = paint.getFontMetricsInt();
            int middle = (own.ascent + own.descent) / 2;
            room.ascent = middle - high / 2;
            room.descent = room.ascent + high;
            room.top = room.ascent;
            room.bottom = room.descent;
        }
        return wide + 2 * gap;
    }

    @Override
    public void draw(
            Canvas canvas, CharSequence text, int start, int end, float x, int top, int y, int bottom, Paint paint) {
        if (ground == null) return;
        Paint.FontMetricsInt own = paint.getFontMetricsInt();
        int middle = y + (own.ascent + own.descent) / 2;
        int left = Math.round(x) + gap;
        ground.setBounds(left, middle - high / 2, left + wide, middle - high / 2 + high);
        ground.draw(canvas);
        float digit = paint.measureText(text, start, end);
        canvas.drawText(text, start, end, left + (wide - digit) / 2, y, paint);
    }
}
