package codearena.shell;

import android.annotation.SuppressLint;
import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.Path;
import android.view.View;

/** Four corners over the camera's picture, for the code to stand between. */
@SuppressLint("ViewConstructor")
final class Corners extends View {
    private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Path path = new Path();
    private final int wide;
    private final int round;

    Corners(Context context, int wide, int thick, int round, int colour) {
        super(context);
        this.wide = wide;
        this.round = round;
        paint.setStyle(Paint.Style.STROKE);
        paint.setStrokeWidth(thick);
        paint.setStrokeCap(Paint.Cap.ROUND);
        paint.setColor(colour);
        setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_NO);
    }

    @Override
    protected void onDraw(Canvas canvas) {
        super.onDraw(canvas);
        // Turned, or on a small phone: what fits the smaller side.
        float side = Math.min(wide, Math.min(getWidth(), getHeight()) * 0.8f);
        float arm = side / 6;
        float x = (getWidth() - side) / 2;
        float y = (getHeight() - side) / 2;
        path.reset();
        path.moveTo(0, round + arm);
        path.lineTo(0, round);
        path.quadTo(0, 0, round, 0);
        path.lineTo(round + arm, 0);
        for (int corner = 0; corner < 4; corner++) {
            canvas.save();
            canvas.translate(x, y);
            canvas.rotate(90 * corner, side / 2, side / 2);
            canvas.drawPath(path, paint);
            canvas.restore();
        }
    }
}
