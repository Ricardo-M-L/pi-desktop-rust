package dev.pi.remote.rust;

import android.content.ClipData;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.net.Uri;
import android.os.Process;
import java.util.List;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

/** Read the Android share envelope. The Rust client stages the streams and owns the draft. */
final class IncomingIntent {
    static String read(Context context, Intent intent, boolean warm) {
        if (intent == null) return null;
        String action = intent.getAction();
        try {
            if (warm && Intent.ACTION_VIEW.equals(action)) {
                Uri link = intent.getData();
                if (link != null && "pidesk".equals(link.getScheme()) && "pair".equals(link.getHost())) {
                    return new JSONObject().put("link", link.toString()).toString();
                }
                return null;
            }
            boolean multiple = Intent.ACTION_SEND_MULTIPLE.equals(action);
            if (!multiple && !Intent.ACTION_SEND.equals(action)) return null;
            JSONObject envelope = new JSONObject();
            CharSequence text = intent.getCharSequenceExtra(Intent.EXTRA_TEXT);
            envelope.put("text", text == null ? "" : text.toString());
            envelope.put("subject", intent.getStringExtra(Intent.EXTRA_SUBJECT));
            JSONArray streams = new JSONArray();
            if (multiple) {
                List<?> items = intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM);
                if (items != null) {
                    for (int i = 0; i < Math.min(items.size(), 9); i++) add(context, streams, items.get(i));
                }
            } else {
                add(context, streams, intent.getParcelableExtra(Intent.EXTRA_STREAM));
            }
            if (streams.length() == 0) {
                ClipData clip = intent.getClipData();
                if (clip != null) {
                    for (int i = 0; i < Math.min(clip.getItemCount(), 9); i++) add(context, streams, clip.getItemAt(i).getUri());
                }
            }
            return envelope.put("uris", streams).toString();
        } catch (RuntimeException | JSONException invalid) {
            return null;
        }
    }

    private static void add(Context context, JSONArray streams, Object value) {
        if (!(value instanceof Uri)) return;
        Uri uri = (Uri) value;
        if (!"content".equals(uri.getScheme()) || uri.getAuthority() == null) return;
        // An externally supplied Intent cannot use the receiver's private provider.
        String authority = uri.getAuthority();
        authority = authority.substring(authority.lastIndexOf('@') + 1);
        if (authority.equals(context.getPackageName() + ".capture")) return;
        if (context.checkUriPermission(uri, Process.myPid(), Process.myUid(),
                Intent.FLAG_GRANT_READ_URI_PERMISSION) != PackageManager.PERMISSION_GRANTED) return;
        streams.put(uri.toString());
    }
}
