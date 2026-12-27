package codearena.shell;

import android.animation.ValueAnimator;
import android.annotation.SuppressLint;
import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.view.View;
import android.view.animation.LinearInterpolator;

/** A ring with a part of it in the accent's colour, that goes round while something is waited for. */
@SuppressLint("ViewConstructor")
final class Ring extends View {
    private static final long ROUND = 900;

    private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final int size;
    private final int line;
    private final int accent;
    private final float thick;

    /** Null where the person has turned movement off: then the ring stands. */
    private ValueAnimator turns;

    Ring(Context context, int size, float thick, int line, int accent) {
        super(context);
        this.size = size;
        this.thick = thick;
        this.line = line;
        this.accent = accent;
        paint.setStyle(Paint.Style.STROKE);
        paint.setStrokeWidth(thick);
        setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_NO);
    }

    @Override
    protected void onMeasure(int width, int height) {
        setMeasuredDimension(size, size);
    }

    @Override
    protected void onAttachedToWindow() {
        super.onAttachedToWindow();
        if (!ValueAnimator.areAnimatorsEnabled()) return;
        turns = ValueAnimator.ofFloat(0, 360);
        turns.setDuration(ROUND);
        turns.setRepeatCount(ValueAnimator.INFINITE);
        turns.setInterpolator(new LinearInterpolator());
        turns.addUpdateListener(each -> invalidate());
        turns.start();
    }

    @Override
    protected void onDetachedFromWindow() {
        if (turns != null) turns.cancel();
        turns = null;
        super.onDetachedFromWindow();
    }

    @Override
    protected void onDraw(Canvas canvas) {
        super.onDraw(canvas);
        float in = thick / 2;
        paint.setColor(line);
        canvas.drawOval(in, in, size - in, size - in, paint);
        float at = turns == null ? 0 : (float) turns.getAnimatedValue();
        paint.setColor(accent);
        canvas.drawArc(in, in, size - in, size - in, at - 90, 90, false, paint);
    }
}
