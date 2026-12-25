package codearena.shell;

import static org.junit.Assert.assertArrayEquals;
import static org.junit.Assert.assertNull;

import java.nio.ByteBuffer;
import org.junit.Test;

public class PictureTest {
    /** A camera's rows are often longer than the picture is wide, and the last one stops where the picture does. */
    @Test
    public void theRowsArePutTogetherWithoutWhatLiesBetweenThem() {
        byte[] plane = {1, 2, 3, 0, 0, 4, 5, 6, 0, 0, 7, 8, 9};
        ByteBuffer from = ByteBuffer.wrap(plane);
        assertArrayEquals(new byte[] {1, 2, 3, 4, 5, 6, 7, 8, 9}, Picture.rows(from, 5, 3, 3));
        // The same buffer again: where it was read to does not count.
        assertArrayEquals(new byte[] {1, 2, 3, 4, 5, 6, 7, 8, 9}, Picture.rows(from, 5, 3, 3));
        assertArrayEquals(new byte[] {1, 2, 3, 4}, Picture.rows(ByteBuffer.wrap(new byte[] {1, 2, 3, 4}), 2, 2, 2));
    }

    @Test
    public void theLargestSizeBothCanDoThatIsNotTooLarge() {
        int[][] seen = {{4000, 3000}, {1920, 1080}, {1280, 720}, {1280, 960}, {640, 480}};
        int[][] shown = {{1920, 1080}, {1280, 720}, {640, 480}};
        assertArrayEquals(new int[] {1280, 720}, Picture.size(seen, shown));
        assertArrayEquals(new int[] {1280, 960}, Picture.size(seen, seen));
        // Only large ones: the smallest of them.
        int[][] large = {{4000, 3000}, {1920, 1080}};
        assertArrayEquals(new int[] {1920, 1080}, Picture.size(large, large));
        assertNull(Picture.size(new int[][] {{1, 1}}, new int[][] {{2, 2}}));
        assertNull(Picture.size(new int[0][], shown));
    }

    /** Turning the phone: the camera's picture is always wide, and stands upright when the phone does. */
    @Test
    public void thePictureKeepsItsShapeHoweverThePhoneIsHeld() {
        int[] size = {1280, 960};
        // Held upright, the sensor lies across: turned by a quarter.
        assertArrayEquals(new int[] {0, 280, 1080, 1720}, Picture.place(1080, 2000, size, 90, 0));
        assertArrayEquals(new int[] {0, 280, 1080, 1720}, Picture.place(1080, 2000, size, 90, 180));
        // On its side.
        assertArrayEquals(new int[] {280, 0, 1720, 1080}, Picture.place(2000, 1080, size, 90, 90));
        assertArrayEquals(new int[] {280, 0, 1720, 1080}, Picture.place(2000, 1080, size, 270, 270));
        // A tablet whose sensor stands as its screen does.
        assertArrayEquals(new int[] {280, 0, 1720, 1080}, Picture.place(2000, 1080, size, 0, 0));
        assertArrayEquals(new int[] {0, 0, 0, 0}, Picture.place(0, 0, size, 90, 0));
    }
}
