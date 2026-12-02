package dev.pi.fixture.share;

import android.app.Activity;
import android.content.*;
import android.database.*;
import android.net.Uri;
import android.os.*;
import android.provider.OpenableColumns;
import java.io.*;
import java.util.ArrayList;

/** Separate application UID used to exercise ordinary Android share intents and expiring URI grants. */
public class Sender extends Activity {
    private static final String AUTHORITY = "dev.pi.fixture.share.files";
    private static final String[] NAMES = {"Release-notes.txt", "Review-summary.txt"};
    static Uri uri(String name) { return new Uri.Builder().scheme("content").authority(AUTHORITY).appendPath(name).build(); }

    @Override protected void onCreate(Bundle saved) {
        super.onCreate(saved);
        try {
            String target = getIntent().getStringExtra("target");
            if (!"dev.pi.remote.rust".equals(target) && !"dev.pi.remote".equals(target)) return;
            ArrayList<Uri> items = new ArrayList<>();
            for (int index = 0; index < NAMES.length; index++) {
                String name = NAMES[index];
                byte[] payload = new byte[65536];
                java.util.Arrays.fill(payload, (byte) ('A' + index));
                try (FileOutputStream out = openFileOutput(name, MODE_PRIVATE)) { out.write(payload); }
                items.add(uri(name));
            }
            boolean single = getIntent().getBooleanExtra("single", false);
            Intent share = new Intent(single ? Intent.ACTION_SEND : Intent.ACTION_SEND_MULTIPLE);
            share.setType("text/plain");
            share.setPackage(target);
            if (single) {
                share.putExtra(Intent.EXTRA_STREAM, items.get(0));
            } else {
                share.putExtra(Intent.EXTRA_SUBJECT, "Release handoff");
                share.putExtra(Intent.EXTRA_TEXT, "Check both documents");
                share.putParcelableArrayListExtra(Intent.EXTRA_STREAM, items);
            }
            ClipData clip = ClipData.newUri(getContentResolver(), "Release documents", items.get(0));
            if (!single) clip.addItem(new ClipData.Item(items.get(1)));
            share.setClipData(clip);
            share.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
            startActivity(getIntent().getBooleanExtra("chooser", false) ? Intent.createChooser(share, null) : share);
        } catch (IOException error) {
            throw new IllegalStateException(error);
        } finally { finish(); }
    }

    public static class Revoke extends BroadcastReceiver {
        @Override public void onReceive(Context context, Intent intent) {
            boolean removed = true;
            for (String name : NAMES) {
                context.revokeUriPermission(uri(name), Intent.FLAG_GRANT_READ_URI_PERMISSION);
                removed &= context.deleteFile(name);
            }
            setResultCode(removed ? 201 : 400);
        }
    }

    public static class Files extends ContentProvider {
        @Override public boolean onCreate() { return true; }
        private String name(Uri uri) {
            for (String name : NAMES) if (uri(name).equals(uri)) return name;
            throw new IllegalArgumentException("Unknown fixture file");
        }
        @Override public ParcelFileDescriptor openFile(Uri uri, String mode) throws FileNotFoundException {
            if (!"r".equals(mode)) throw new FileNotFoundException("Read only");
            return ParcelFileDescriptor.open(getContext().getFileStreamPath(name(uri)), ParcelFileDescriptor.MODE_READ_ONLY);
        }
        @Override public String getType(Uri uri) { name(uri); return "text/plain"; }
        @Override public Cursor query(Uri uri, String[] fields, String selection, String[] args, String sort) {
            String name = name(uri);
            if (fields == null) fields = new String[]{OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE};
            MatrixCursor result = new MatrixCursor(fields);
            MatrixCursor.RowBuilder row = result.newRow();
            for (String field : fields) row.add(OpenableColumns.DISPLAY_NAME.equals(field) ? name :
                OpenableColumns.SIZE.equals(field) ? getContext().getFileStreamPath(name).length() : null);
            return result;
        }
        @Override public Uri insert(Uri u, ContentValues v) { throw new UnsupportedOperationException(); }
        @Override public int update(Uri u, ContentValues v, String s, String[] a) { throw new UnsupportedOperationException(); }
        @Override public int delete(Uri u, String s, String[] a) { throw new UnsupportedOperationException(); }
    }
}
