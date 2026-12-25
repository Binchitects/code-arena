package codearena.shell;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertNull;

import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.List;
import org.junit.Test;

/**
 * code-squares.txt is the code of the protocol's example (shell_code.jsonl), drawn once by another program (qrencode -l
 * M): a row a line, 1 is dark. So what is read here was not written by the library that reads it.
 */
public class CodesTest {
    private static final int EACH = 5;

    private static List<String> squares() throws IOException {
        return Files.readAllLines(Path.of("src/test/resources/code-squares.txt"));
    }

    private static String text() throws IOException {
        Path example = Path.of("../../crates/ca-cli/tests/fixtures/phone/shell_code.jsonl");
        String line = new String(Files.readAllBytes(example), StandardCharsets.UTF_8);
        int from = line.indexOf("CODEARENA1:");
        return line.substring(from, line.indexOf('"', from));
    }

    /** The squares in a picture of w x h, grey and not quite even, with the code at (x, y), turned by quarters. */
    private static byte[] picture(int w, int h, int x, int y, int quarters) throws IOException {
        List<String> rows = squares();
        int n = rows.size();
        byte[] light = new byte[w * h];
        for (int i = 0; i < light.length; i++) light[i] = (byte) (150 + i % 13);
        for (int r = 0; r < n * EACH; r++) {
            for (int c = 0; c < n * EACH; c++) {
                int row = r / EACH;
                int column = c / EACH;
                for (int q = 0; q < quarters; q++) {
                    int was = row;
                    row = n - 1 - column;
                    column = was;
                }
                boolean dark = rows.get(row).charAt(column) == '1';
                light[(y + r) * w + x + c] = (byte) ((dark ? 40 : 200) + (r + c) % 11);
            }
        }
        return light;
    }

    @Test
    public void theProgramsCodeIsReadHoweverThePhoneIsHeld() throws IOException {
        for (int quarters = 0; quarters < 4; quarters++) {
            assertEquals(text(), Codes.read(picture(640, 480, 200, 100, quarters), 640, 480));
        }
    }

    @Test
    public void aPictureWithNoCodeOrPartOfOneSaysNothing() throws IOException {
        assertNull(Codes.read(new byte[640 * 480], 640, 480));
        byte[] half = picture(640, 480, 200, 100, 0);
        for (int i = 640 * 230; i < half.length; i++) half[i] = (byte) 160;
        assertNull(Codes.read(half, 640, 480));
    }
}
