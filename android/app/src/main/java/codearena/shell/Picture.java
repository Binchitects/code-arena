package codearena.shell;

import java.nio.ByteBuffer;

/** The arithmetic of the camera's picture. No Android in it: unit tests run it. */
final class Picture {
    /** Enough for a code held in front of the phone, and little enough to be looked through many times a second. */
    private static final int MOST = 1280 * 960;

    private Picture() {}

    /** The light of each point, row after row: the camera's rows may be longer than the picture is wide. */
    static byte[] rows(ByteBuffer plane, int each, int width, int height) {
        ByteBuffer from = plane.duplicate();
        byte[] light = new byte[width * height];
        for (int row = 0; row < height; row++) {
            from.position(row * each);
            from.get(light, row * width, width);
        }
        return light;
    }

    /** The largest size {width, height} on both lists that is not larger than MOST, else the smallest; null: none. */
    static int[] size(int[][] seen, int[][] shown) {
        int[] best = null;
        for (int[] s : seen) {
            for (int[] t : shown) {
                if (s[0] == t[0] && s[1] == t[1] && (best == null || better(s, best))) best = s;
            }
        }
        return best;
    }

    private static boolean better(int[] a, int[] b) {
        long one = (long) a[0] * a[1];
        long two = (long) b[0] * b[1];
        boolean fits = one <= MOST;
        if (fits != (two <= MOST)) return fits;
        return fits ? one > two : one < two;
    }

    /**
     * Where a picture of that size stands in the middle of a room, whole: {left, top, right, bottom}. sensor and screen
     * are how far each is turned, in degrees: a quarter between them, and the picture stands on its side.
     */
    static int[] place(int width, int height, int[] size, int sensor, int screen) {
        boolean turned = (sensor - screen) % 180 != 0;
        long w = turned ? size[1] : size[0];
        long h = turned ? size[0] : size[1];
        int wide = (int) Math.min(width, height * w / h);
        int high = (int) Math.min(height, width * h / w);
        int left = (width - wide) / 2;
        int top = (height - high) / 2;
        return new int[] {left, top, left + wide, top + high};
    }
}
