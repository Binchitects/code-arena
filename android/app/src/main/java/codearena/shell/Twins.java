package codearena.shell;

import android.annotation.SuppressLint;
import android.content.Context;
import android.view.View;
import android.view.ViewGroup;
import android.widget.TextView;

/**
 * Two buttons beside each other, as wide and as high as one another; one alone has the whole width. With letters so
 * large that one of them would need more than two lines they stand one over the other.
 */
@SuppressLint("ViewConstructor")
final class Twins extends ViewGroup {
    private static final int LINES = 2;

    private final int gap;
    private boolean stacked;

    Twins(Context context, int gap) {
        super(context);
        this.gap = gap;
    }

    private int shown() {
        int all = 0;
        for (int i = 0; i < getChildCount(); i++) if (getChildAt(i).getVisibility() != GONE) all++;
        return all;
    }

    @Override
    protected void onMeasure(int width, int height) {
        int wide = MeasureSpec.getSize(width);
        int count = shown();
        stacked = false;
        int high = measures(count < 2 ? wide : (wide - gap * (count - 1)) / count);
        for (int i = 0; i < getChildCount(); i++) {
            View each = getChildAt(i);
            boolean long_ = each instanceof TextView && ((TextView) each).getLineCount() > LINES;
            if (each.getVisibility() != GONE && count > 1 && long_) stacked = true;
        }
        if (stacked) high = measures(wide);
        // All as high as the highest.
        for (int i = 0; i < getChildCount(); i++) {
            View each = getChildAt(i);
            if (each.getVisibility() == GONE) continue;
            each.measure(exactly(each.getMeasuredWidth()), exactly(high));
        }
        setMeasuredDimension(wide, stacked ? high * count + gap * (count - 1) : high);
    }

    private int measures(int wide) {
        int high = 0;
        for (int i = 0; i < getChildCount(); i++) {
            View each = getChildAt(i);
            if (each.getVisibility() == GONE) continue;
            each.measure(exactly(wide), MeasureSpec.makeMeasureSpec(0, MeasureSpec.UNSPECIFIED));
            high = Math.max(high, each.getMeasuredHeight());
        }
        return high;
    }

    private static int exactly(int size) {
        return MeasureSpec.makeMeasureSpec(size, MeasureSpec.EXACTLY);
    }

    @Override
    protected void onLayout(boolean changed, int left, int top, int right, int bottom) {
        boolean back = getLayoutDirection() == LAYOUT_DIRECTION_RTL;
        int along = 0;
        for (int i = 0; i < getChildCount(); i++) {
            View each = getChildAt(i);
            if (each.getVisibility() == GONE) continue;
            int wide = each.getMeasuredWidth();
            int high = each.getMeasuredHeight();
            if (stacked) {
                each.layout(0, along, wide, along + high);
                along += high + gap;
            } else {
                int x = back ? right - left - along - wide : along;
                each.layout(x, 0, x + wide, high);
                along += wide + gap;
            }
        }
    }
}
