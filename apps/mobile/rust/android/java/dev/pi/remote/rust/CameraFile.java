package dev.pi.remote.rust;

import android.content.ContentProvider;
import android.content.ContentValues;
import android.content.Context;
import android.database.Cursor;
import android.database.MatrixCursor;
import android.net.Uri;
import android.os.ParcelFileDescriptor;
import android.provider.OpenableColumns;
import java.io.File;
import java.io.FileNotFoundException;

/** Grants a selected camera access to one app-private JPEG via an Android content URI. */
public final class CameraFile extends ContentProvider {
    private static File file(Context ctx,Uri uri) {
        String name=uri.getLastPathSegment();
        if(uri.getPathSegments().size()!=1 || name==null || !name.matches("[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}\\.jpg"))
            throw new IllegalArgumentException("Unknown camera item");
        return new File(new File(ctx.getCacheDir(),"capture"),name);
    }
    static void remove(Context ctx,Uri uri) { file(ctx,uri).delete(); }
    @Override public boolean onCreate() {
        File[] captures = new File(getContext().getCacheDir(),"capture").listFiles();
        long cutoff = System.currentTimeMillis() - 7L * 24 * 60 * 60 * 1000;
        if (captures != null) {
            for (File capture : captures) {
                if (capture.isFile() && capture.lastModified() < cutoff) capture.delete();
            }
        }
        return true;
    }
    @Override public ParcelFileDescriptor openFile(Uri uri,String mode) throws FileNotFoundException {
        File f=file(getContext(),uri);
        if(!f.getParentFile().isDirectory() && !f.getParentFile().mkdirs() && !f.getParentFile().isDirectory())
            throw new FileNotFoundException("Camera storage unavailable");
        return ParcelFileDescriptor.open(f,ParcelFileDescriptor.parseMode(mode));
    }
    @Override public String getType(Uri uri) {file(getContext(),uri);return "image/jpeg";}
    @Override public Cursor query(Uri u,String[] cols,String selection,String[] args,String sort) {
        File f=file(getContext(),u);
        if(cols==null) cols=new String[]{OpenableColumns.DISPLAY_NAME,OpenableColumns.SIZE};
        MatrixCursor cursor=new MatrixCursor(cols);
        MatrixCursor.RowBuilder row=cursor.newRow();
        for(String col:cols) row.add(OpenableColumns.DISPLAY_NAME.equals(col) ? f.getName() :
            OpenableColumns.SIZE.equals(col) ? f.length() : null);
        return cursor;
    }
    @Override public Uri insert(Uri u,ContentValues v) {throw new UnsupportedOperationException();}
    @Override public int update(Uri u,ContentValues v,String where,String[] a) {throw new UnsupportedOperationException();}
    @Override public int delete(Uri u,String where,String[] a) {throw new UnsupportedOperationException();}
}
