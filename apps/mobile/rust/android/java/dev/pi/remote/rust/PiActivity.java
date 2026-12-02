package dev.pi.remote.rust;

import android.app.NativeActivity;
import android.content.ClipData;
import android.content.Intent;
import android.database.Cursor;
import android.graphics.Bitmap;
import android.graphics.Rect;
import android.view.View;
import android.view.WindowInsets;
import android.graphics.ImageDecoder;
import android.net.Uri;
import android.os.ParcelFileDescriptor;
import android.os.Bundle;
import java.util.concurrent.atomic.AtomicReference;
import android.provider.MediaStore;
import android.provider.OpenableColumns;
import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.util.UUID;
import org.json.JSONArray;
import org.json.JSONObject;

/** Platform callbacks and codecs unavailable through NativeActivity's NDK interface. */
public final class PiActivity extends NativeActivity {
    static { System.loadLibrary("pi_mobile_native"); }
    private static native void wakeForIncoming();
    private static final int PICK = 4921, SCAN_PERMISSION = 4922, PHOTO_PERMISSION = 4923;
    private static final String CAMERA_PERMISSION = android.Manifest.permission.CAMERA;
    private static native void scannerPermission(long id, boolean allowed, int rotation);
    private static native boolean stopScanner(boolean onlyRunning);
    private long scanId;
    private boolean resumed;

    public void requestScannerPermission(long id) {
        runOnUiThread(() -> {
            scanId = id;
            if (hasCameraPermission()) deliverScannerPermission();
            else requestPermissions(new String[]{CAMERA_PERMISSION}, SCAN_PERMISSION);
        });
    }
    private boolean hasCameraPermission() {
        return checkSelfPermission(CAMERA_PERMISSION) == android.content.pm.PackageManager.PERMISSION_GRANTED;
    }
    private void deliverScannerPermission() {
        if (resumed && scanId != 0 && hasCameraPermission())
            scannerPermission(scanId, true, getWindowManager().getDefaultDisplay().getRotation());
    }
    @Override protected void onResume() {
        super.onResume();
        resumed = true;
        deliverScannerPermission();
    }
    @Override public void onConfigurationChanged(android.content.res.Configuration config) {
        super.onConfigurationChanged(config);
        deliverScannerPermission();
    }
    @Override protected void onPause() {
        resumed = false;
        if (stopScanner(true)) scanId = 0;
        super.onPause();
    }
    @Override public void onBackPressed() {
        if (stopScanner(false)) scanId = 0;
        else super.onBackPressed();
    }
    @Override public void onRequestPermissionsResult(int code, String[] names, int[] results) {
        super.onRequestPermissionsResult(code, names, results);
        if (code == SCAN_PERMISSION) {
            if (hasCameraPermission()) deliverScannerPermission();
            else {
                scannerPermission(scanId, false, 0);
                scanId = 0;
            }
        } else if (code == PHOTO_PERMISSION) {
            if (hasCameraPermission()) chooseAttachment("camera");
            else result.set("[]");
        }
    }
    private Uri camera;
    private final AtomicReference<String> result = new AtomicReference<>();
    private String pendingShare, pendingPair;

    private final Rect visibleFrame = new Rect();
    private final int[] decorOrigin = new int[2];
    private volatile int visibleBottom = Integer.MAX_VALUE;

    // The Rust surface lays out behind the status bar. Forward the visible bottom
    // relative to the window so controls stay above the soft keyboard.
    public int piVisibleBottom() { return visibleBottom; }

    private void measureVisibleBottom(View decor) {
        WindowInsets insets = decor.getRootWindowInsets();
        if (android.os.Build.VERSION.SDK_INT >= 30 && insets != null) {
            int ime = insets.getInsets(WindowInsets.Type.ime()).bottom;
            visibleBottom = ime > 0 ? decor.getHeight() - ime : Integer.MAX_VALUE;
        } else {
            decor.getWindowVisibleDisplayFrame(visibleFrame);
            decor.getLocationOnScreen(decorOrigin);
            visibleBottom = visibleFrame.bottom - decorOrigin[1];
        }
    }

    @Override protected void onCreate(Bundle saved) {
        if (saved == null) pendingShare = IncomingIntent.read(this, getIntent(), false);
        else {
            pendingShare = saved.getString("pi.share");
            pendingPair = saved.getString("pi.pair");
        }
        super.onCreate(saved);
        View decor = getWindow().getDecorView();
        decor.getViewTreeObserver().addOnGlobalLayoutListener(() -> measureVisibleBottom(decor));
    }

    @Override protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        setIntent(intent);
        String event = IncomingIntent.read(this, intent, true);
        if (event != null) {
            synchronized (this) {
                if (Intent.ACTION_VIEW.equals(intent.getAction())) pendingPair = event;
                else pendingShare = event;
            }
            wakeForIncoming();
        }
    }

    @Override protected synchronized void onSaveInstanceState(Bundle out) {
        super.onSaveInstanceState(out);
        out.putString("pi.share", pendingShare);
        out.putString("pi.pair", pendingPair);
    }

    public synchronized String takeIncomingIntent() {
        // A pairing link arriving before the next native frame must preserve a waiting share.
        if (pendingPair == null && pendingShare == null) return null;
        String values = pendingPair == null ? pendingShare :
                pendingShare == null ? pendingPair : pendingPair + "," + pendingShare;
        pendingShare = null;
        pendingPair = null;
        return "[" + values + "]";
    }

    public void chooseAttachment(String source) {
        runOnUiThread(() -> {
            try {
                Intent intent;
                if ("camera".equals(source)) {
                    if (!hasCameraPermission()) {
                        requestPermissions(new String[]{CAMERA_PERMISSION}, PHOTO_PERMISSION);
                        return;
                    }
                    camera = new Uri.Builder().scheme("content").authority(getPackageName()+".capture")
                        .appendPath(UUID.randomUUID().toString()+".jpg").build();
                    intent = new Intent(MediaStore.ACTION_IMAGE_CAPTURE);
                    intent.putExtra(MediaStore.EXTRA_OUTPUT, camera);
                    intent.setClipData(ClipData.newRawUri("Photo", camera));
                    intent.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_GRANT_WRITE_URI_PERMISSION);
                } else {
                    intent = new Intent(Intent.ACTION_OPEN_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE);
                    intent.setType("photo".equals(source) ? "image/*" : "*/*");
                    intent.putExtra(Intent.EXTRA_ALLOW_MULTIPLE,true);
                }
                startActivityForResult(intent,PICK);
            } catch (RuntimeException e) {
                camera=null;
                result.set(JSONObject.quote(e.toString()));
            }
        });
    }
    @Override protected void onActivityResult(int request, int code, Intent data) {
        super.onActivityResult(request,code,data);
        if (request!=PICK) return;
        JSONArray selected=new JSONArray();
        if (code==RESULT_OK) {
            if (camera!=null) selected.put(camera.toString());
            else if (data!=null && data.getClipData()!=null) {
                ClipData clips=data.getClipData();
                for(int i=0;i<clips.getItemCount();i++) add(selected,clips.getItemAt(i).getUri());
            } else if (data!=null) add(selected,data.getData());
        } else if (camera!=null) CameraFile.remove(this,camera);
        camera=null;
        result.set(selected.toString());
    }
    private static void add(JSONArray list, Uri uri) {
        if(uri!=null && "content".equals(uri.getScheme())) list.put(uri.toString());
    }
    public String takeAttachmentResult() {
        return result.getAndSet(null);
    }
    public String describeAttachment(String value) throws Exception {
        Uri uri=Uri.parse(value);
        String name=uri.getLastPathSegment();
        try(Cursor c=getContentResolver().query(uri,new String[]{OpenableColumns.DISPLAY_NAME},null,null,null)) {
            if(c!=null && c.moveToFirst() && !c.isNull(0)) name=c.getString(0);
        }
        return new JSONObject().put("name", name==null ? "file" : name)
            .put("mime", getContentResolver().getType(uri)).toString();
    }
    public int openAttachment(String value) throws IOException {
        ParcelFileDescriptor p=getContentResolver().openFileDescriptor(Uri.parse(value),"r");
        if(p==null) throw new IOException("File is unavailable");
        try { return p.detachFd(); } finally { p.close(); }
    }
    public int openPhoto(String value,int edge,int quality) throws IOException {
        Bitmap bitmap=ImageDecoder.decodeBitmap(ImageDecoder.createSource(getContentResolver(),Uri.parse(value)),
            (decoder,info,source)->{
                int w=info.getSize().getWidth(), h=info.getSize().getHeight();
                float scale=(float)edge/Math.max(w,h);
                if(scale<1) decoder.setTargetSize(Math.max(1,Math.round(w*scale)),Math.max(1,Math.round(h*scale)));
                decoder.setAllocator(ImageDecoder.ALLOCATOR_SOFTWARE);
            });
        File temp=null;
        try {
            temp=File.createTempFile("photo-",".jpg",getCacheDir());
            try(FileOutputStream out=new FileOutputStream(temp)) {
                if(!bitmap.compress(Bitmap.CompressFormat.JPEG,quality,out)) throw new IOException("JPEG encoding failed");
            }
            try(ParcelFileDescriptor fd=ParcelFileDescriptor.open(temp,ParcelFileDescriptor.MODE_READ_ONLY)) {return fd.detachFd();}
        } finally {
            bitmap.recycle();
            if(temp!=null) temp.delete();
        }
    }
}
