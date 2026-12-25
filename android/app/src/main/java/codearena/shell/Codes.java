package codearena.shell;

import com.google.zxing.BinaryBitmap;
import com.google.zxing.DecodeHintType;
import com.google.zxing.PlanarYUVLuminanceSource;
import com.google.zxing.ReaderException;
import com.google.zxing.common.HybridBinarizer;
import com.google.zxing.qrcode.QRCodeReader;
import java.util.Collections;

/** Finds a QR code in a picture and reads its text: the one place that uses ZXing. */
final class Codes {
    private Codes() {}

    /** light: a byte for each point, row after row. null: there is no code in it, or not a whole one. */
    static String read(byte[] light, int width, int height) {
        PlanarYUVLuminanceSource source =
                new PlanarYUVLuminanceSource(light, width, height, 0, 0, width, height, false);
        BinaryBitmap picture = new BinaryBitmap(new HybridBinarizer(source));
        try {
            return new QRCodeReader()
                    .decode(picture, Collections.singletonMap(DecodeHintType.TRY_HARDER, Boolean.TRUE))
                    .getText();
        } catch (ReaderException e) {
            return null;
        }
    }
}
