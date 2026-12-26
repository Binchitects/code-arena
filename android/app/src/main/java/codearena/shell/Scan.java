package codearena.shell;

import android.annotation.SuppressLint;
import android.content.Context;
import android.graphics.ImageFormat;
import android.hardware.camera2.CameraAccessException;
import android.hardware.camera2.CameraCaptureSession;
import android.hardware.camera2.CameraCharacteristics;
import android.hardware.camera2.CameraDevice;
import android.hardware.camera2.CameraManager;
import android.hardware.camera2.CaptureRequest;
import android.hardware.camera2.params.OutputConfiguration;
import android.hardware.camera2.params.SessionConfiguration;
import android.hardware.camera2.params.StreamConfigurationMap;
import android.media.Image;
import android.media.ImageReader;
import android.os.Handler;
import android.os.HandlerThread;
import android.util.Log;
import android.util.Size;
import android.view.SurfaceHolder;
import android.view.SurfaceView;
import android.view.ViewGroup;
import java.util.Arrays;
import java.util.concurrent.Executor;

/**
 * The camera's picture, and the code found in it. The camera is on only while this is on the screen; its pictures are
 * looked through on a thread of their own and kept nowhere. The leave to use the camera is there before this is made.
 */
@SuppressLint("ViewConstructor")
final class Scan extends ViewGroup implements SurfaceHolder.Callback {
    interface Found {
        /** A code's text, once; null: the camera cannot be used. On the main thread. */
        void code(String text);
    }

    private final CameraManager cameras;
    private final Found found;
    private final SurfaceView picture;

    /** Which camera, how its sensor is turned, the size its pictures have. No size: there is none to use. */
    private String id;

    private int sensor;
    private int[] size;

    /** All three are there while the camera is on, or being opened. */
    private HandlerThread thread;

    private ImageReader reader;
    private CameraDevice camera;

    private boolean told;

    Scan(Context context, Found found) {
        super(context);
        this.found = found;
        cameras = context.getSystemService(CameraManager.class);
        picture = new SurfaceView(context);
        choose();
        if (size == null) {
            post(() -> tell(null));
            return;
        }
        // The code is a secret while it is read: the camera's picture is in no picture of the screen either.
        picture.setSecure(true);
        picture.getHolder().setFixedSize(size[0], size[1]);
        picture.getHolder().addCallback(this);
        addView(picture);
        setKeepScreenOn(true);
    }

    /** The camera at the back; a tablet may have only the one in front. */
    private void choose() {
        try {
            for (String each : cameras.getCameraIdList()) {
                CameraCharacteristics about = cameras.getCameraCharacteristics(each);
                Integer looks = about.get(CameraCharacteristics.LENS_FACING);
                boolean back = looks != null && looks == CameraCharacteristics.LENS_FACING_BACK;
                StreamConfigurationMap can = about.get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP);
                if (can == null || (id != null && !back)) continue;
                int[] fits =
                        Picture.size(
                                numbers(can.getOutputSizes(ImageFormat.YUV_420_888)),
                                numbers(can.getOutputSizes(SurfaceHolder.class)));
                if (fits == null) continue;
                Integer turned = about.get(CameraCharacteristics.SENSOR_ORIENTATION);
                id = each;
                size = fits;
                sensor = turned == null ? 0 : turned;
                if (back) return;
            }
        } catch (CameraAccessException | RuntimeException e) {
            Log.w("codearena", "the cameras", e);
        }
    }

    private static int[][] numbers(Size[] sizes) {
        if (sizes == null) return new int[0][];
        int[][] all = new int[sizes.length][];
        for (int i = 0; i < sizes.length; i++) all[i] = new int[] {sizes[i].getWidth(), sizes[i].getHeight()};
        return all;
    }

    // ---- where the picture stands; Android turns what is drawn in it, and its shape is ours to keep ----

    @Override
    protected void onLayout(boolean changed, int left, int top, int right, int bottom) {
        if (size == null) return;
        int[] at = Picture.place(right - left, bottom - top, size, sensor, 90 * getDisplay().getRotation());
        int wide = MeasureSpec.makeMeasureSpec(at[2] - at[0], MeasureSpec.EXACTLY);
        int high = MeasureSpec.makeMeasureSpec(at[3] - at[1], MeasureSpec.EXACTLY);
        picture.measure(wide, high);
        picture.layout(at[0], at[1], at[2], at[3]);
    }

    // ---- the camera, on the main thread ----

    @Override
    public void surfaceCreated(SurfaceHolder holder) {}

    @Override
    public void surfaceChanged(SurfaceHolder holder, int format, int width, int height) {
        // It comes first with the screen's size and then with the one that was asked for.
        if (thread == null && !told && width == size[0] && height == size[1]) open();
    }

    @Override
    public void surfaceDestroyed(SurfaceHolder holder) {
        close();
    }

    @SuppressLint("MissingPermission") // Main asks for it before it shows this.
    private void open() {
        thread = new HandlerThread("camera");
        thread.start();
        Executor main = getContext().getMainExecutor();
        try {
            reader = ImageReader.newInstance(size[0], size[1], ImageFormat.YUV_420_888, 2);
            reader.setOnImageAvailableListener(this::look, new Handler(thread.getLooper()));
            ImageReader mine = reader;
            cameras.openCamera(
                    id,
                    main,
                    new CameraDevice.StateCallback() {
                        @Override
                        public void onOpened(CameraDevice device) {
                            if (reader != mine) {
                                // Closed again while it was being opened.
                                device.close();
                                return;
                            }
                            camera = device;
                            start(device, main);
                        }

                        @Override
                        public void onDisconnected(CameraDevice device) {
                            device.close();
                            if (reader == mine) tell(null);
                        }

                        @Override
                        public void onError(CameraDevice device, int error) {
                            Log.w("codearena", "the camera had a fault: " + error);
                            onDisconnected(device);
                        }
                    });
        } catch (CameraAccessException | RuntimeException e) {
            Log.w("codearena", "the camera did not open", e);
            tell(null);
        }
    }

    private void start(CameraDevice device, Executor main) {
        ImageReader mine = reader;
        CameraCaptureSession.StateCallback ready =
                new CameraCaptureSession.StateCallback() {
                    @Override
                    public void onConfigured(CameraCaptureSession session) {
                        if (reader != mine) return;
                        try {
                            // This template keeps the picture sharp by itself, where the camera can.
                            CaptureRequest.Builder each = device.createCaptureRequest(CameraDevice.TEMPLATE_PREVIEW);
                            each.addTarget(picture.getHolder().getSurface());
                            each.addTarget(mine.getSurface());
                            session.setRepeatingRequest(each.build(), null, null);
                        } catch (CameraAccessException | RuntimeException e) {
                            Log.w("codearena", "the camera did not start", e);
                            tell(null);
                        }
                    }

                    @Override
                    public void onConfigureFailed(CameraCaptureSession session) {
                        if (reader == mine) tell(null);
                    }
                };
        try {
            device.createCaptureSession(
                    new SessionConfiguration(
                            SessionConfiguration.SESSION_REGULAR,
                            Arrays.asList(
                                    new OutputConfiguration(picture.getHolder().getSurface()),
                                    new OutputConfiguration(mine.getSurface())),
                            main,
                            ready));
        } catch (CameraAccessException | RuntimeException e) {
            Log.w("codearena", "the camera did not start", e);
            tell(null);
        }
    }

    private void close() {
        if (thread == null) return;
        if (camera != null) camera.close();
        ImageReader mine = reader;
        // After the picture that may be looked at now: it is read out of the reader's own memory.
        if (mine != null) new Handler(thread.getLooper()).post(mine::close);
        thread.quitSafely();
        thread = null;
        reader = null;
        camera = null;
    }

    private void tell(String text) {
        if (told) return;
        told = true;
        close();
        found.code(text);
    }

    // ---- each picture, on the thread "camera" ----

    private void look(ImageReader from) {
        String text;
        try (Image image = from.acquireLatestImage()) {
            if (image == null) return;
            // The first of the three planes is the light.
            Image.Plane light = image.getPlanes()[0];
            int width = image.getWidth();
            int height = image.getHeight();
            byte[] rows = Picture.rows(light.getBuffer(), light.getRowStride(), width, height);
            text = Codes.read(rows, width, height);
        } catch (RuntimeException e) {
            Log.w("codearena", "a picture could not be read", e);
            return;
        }
        if (text != null) post(() -> tell(text));
    }
}
