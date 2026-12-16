package dev.aurora.player;

import android.Manifest;
import android.app.Activity;
import android.content.ContentResolver;
import android.content.ContentUris;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.database.ContentObserver;
import android.database.Cursor;
import android.graphics.Bitmap;
import android.net.Uri;
import android.os.Build;
import android.os.Environment;
import android.os.Handler;
import android.os.Looper;
import android.os.ParcelFileDescriptor;
import android.provider.MediaStore;
import android.provider.Settings;
import android.util.Log;
import android.util.Size;

import java.io.ByteArrayOutputStream;

/**
 * Biblioteca do aparelho para o Aurora (Rust, src/library_source/android.rs): permissão de
 * leitura de áudio, consulta ao MediaStore, observador de mudanças e acesso aos arquivos.
 *
 * Os métodos estáticos públicos são chamados pelo Rust de threads nativas; o que mexe com a
 * Activity vai para a thread principal. Eventos para o Rust saem por {@code nativeEvent}.
 */
public final class AuroraLibrary {
    private static final String TAG = "AuroraLibrary";
    private static final String PREFS = "aurora_library";
    private static final String PREF_ASKED = "asked";
    private static final String PREF_BLOCKED = "blocked";
    static final int REQUEST_CODE = 42;

    // Mesmos códigos de src/library_source/android.rs.
    static final int ACCESS_GRANTED = 0;
    static final int ACCESS_NOT_ASKED = 1;
    static final int ACCESS_DENIED = 2;
    static final int ACCESS_BLOCKED = 3;

    static final int EVENT_ACCESS = 0;
    static final int EVENT_CHANGED = 1;

    /** Separadores da resposta de {@link #query}: campo e linha (nunca aparecem em tags). */
    private static final char FIELD = '\u001f';
    private static final char ROW = '\u001e';

    private static volatile Context sApp;
    private static final Handler MAIN = new Handler(Looper.getMainLooper());
    private static ContentObserver sObserver;
    private static int sLastAccess = -1;

    private AuroraLibrary() {}

    // ───────────── Rust → Java ─────────────

    public static void init(Context context) {
        sApp = context.getApplicationContext();
        main().post(AuroraLibrary::refreshAccess);
    }

    /** Estado da permissão de leitura de áudio (ACCESS_*). */
    public static int accessState() {
        Context app = sApp;
        if (app == null) return ACCESS_NOT_ASKED;
        if (app.checkSelfPermission(permission()) == PackageManager.PERMISSION_GRANTED) return ACCESS_GRANTED;
        SharedPreferences prefs = prefs(app);
        if (!prefs.getBoolean(PREF_ASKED, false)) return ACCESS_NOT_ASKED;
        return prefs.getBoolean(PREF_BLOCKED, false) ? ACCESS_BLOCKED : ACCESS_DENIED;
    }

    /** Mostra o diálogo de permissão do sistema (se a Activity estiver na frente). */
    public static void requestAccess() {
        main().post(() -> {
            Activity activity = AuroraActivity.resumed();
            if (activity == null) return;
            activity.requestPermissions(new String[] {permission()}, REQUEST_CODE);
        });
    }

    /** Abre a tela do app nos Ajustes do Android (permissão negada com "não perguntar de novo"). */
    public static void openAppSettings() {
        main().post(() -> {
            Context app = sApp;
            if (app == null) return;
            Intent intent = new Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
                    Uri.fromParts("package", app.getPackageName(), null));
            intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
            try {
                app.startActivity(intent);
            } catch (RuntimeException e) {
                Log.w(TAG, "não foi possível abrir os ajustes do app", e);
            }
        });
    }

    /**
     * Faixas do MediaStore: uma linha por faixa (separador ROW), campos separados por FIELD na
     * ordem de {@code device::Row} no Rust. {@code allAudio}: inclui áudio que não é música
     * (podcasts, audiolivros, gravações), mas nunca toques, alarmes e notificações.
     */
    public static String query(boolean allAudio) {
        Context app = sApp;
        if (app == null || accessState() != ACCESS_GRANTED) return null;
        Uri uri = MediaStore.Audio.Media.EXTERNAL_CONTENT_URI;
        boolean q = Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q;
        boolean r = Build.VERSION.SDK_INT >= Build.VERSION_CODES.R;
        String[] projection = {
            MediaStore.Audio.Media._ID,
            MediaStore.Audio.Media.DATA,
            MediaStore.Audio.Media.TITLE,
            MediaStore.Audio.Media.ARTIST,
            MediaStore.Audio.Media.ALBUM,
            "album_artist",
            r ? MediaStore.Audio.Media.GENRE : MediaStore.Audio.Media._ID,
            MediaStore.Audio.Media.YEAR,
            MediaStore.Audio.Media.TRACK,
            r ? MediaStore.Audio.Media.DISC_NUMBER : MediaStore.Audio.Media._ID,
            MediaStore.Audio.Media.DURATION,
            r ? MediaStore.Audio.Media.BITRATE : MediaStore.Audio.Media._ID,
            MediaStore.Audio.Media.MIME_TYPE,
            MediaStore.Audio.Media.DATE_MODIFIED,
            MediaStore.Audio.Media.DATE_ADDED,
            MediaStore.Audio.Media.SIZE,
            q ? MediaStore.Audio.Media.RELATIVE_PATH : MediaStore.Audio.Media._ID,
            MediaStore.Audio.Media.IS_MUSIC,
        };
        String selection = allAudio
                ? MediaStore.Audio.Media.IS_RINGTONE + " = 0 AND " + MediaStore.Audio.Media.IS_ALARM
                        + " = 0 AND " + MediaStore.Audio.Media.IS_NOTIFICATION + " = 0"
                : MediaStore.Audio.Media.IS_MUSIC + " != 0";
        if (q) selection += " AND " + MediaStore.Audio.Media.IS_PENDING + " = 0";
        String root = Environment.getExternalStorageDirectory().getAbsolutePath() + "/";
        StringBuilder out = new StringBuilder();
        try (Cursor c = app.getContentResolver().query(uri, projection, selection, null, null)) {
            if (c == null) return null;
            while (c.moveToNext()) {
                String data = c.getString(1);
                if (data == null) continue;
                for (int i = 0; i < projection.length; i++) {
                    if (i > 0) out.append(FIELD);
                    // Colunas que a versão do Android não tem vieram como _ID: ficam vazias.
                    String v;
                    if (i == 16 && !q) {
                        v = relativePath(data, root);
                    } else if ((i == 6 || i == 9 || i == 11) && !r) {
                        v = null;
                    } else {
                        v = c.getString(i);
                    }
                    if (v != null) out.append(clean(v));
                }
                out.append(ROW);
            }
        } catch (RuntimeException e) {
            Log.w(TAG, "falha ao consultar o MediaStore", e);
            return null;
        }
        return out.toString();
    }

    /**
     * Descritor de leitura para um arquivo que o caminho direto não abre (armazenamento com
     * escopo): procura a faixa no MediaStore pelo caminho e abre pelo content:// dela.
     * O Rust fica dono do descritor. -1 se não der.
     */
    public static int openFd(String path) {
        Uri item = itemFor(path);
        if (item == null) return -1;
        try {
            ParcelFileDescriptor pfd = sApp.getContentResolver().openFileDescriptor(item, "r");
            return pfd != null ? pfd.detachFd() : -1;
        } catch (Exception e) {
            Log.w(TAG, "não foi possível abrir " + item, e);
            return -1;
        }
    }

    /**
     * Capa que o sistema encontra para a faixa (arte embutida ou imagem da pasta, como
     * "cover.jpg", que o app não enxerga só com a permissão de áudio), em JPEG.
     */
    public static byte[] artwork(String path) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) return null;
        Uri item = itemFor(path);
        if (item == null) return null;
        try {
            Bitmap bmp = sApp.getContentResolver().loadThumbnail(item, new Size(640, 640), null);
            ByteArrayOutputStream bytes = new ByteArrayOutputStream();
            bmp.compress(Bitmap.CompressFormat.JPEG, 90, bytes);
            bmp.recycle();
            return bytes.toByteArray();
        } catch (Exception e) {
            return null;
        }
    }

    // ───────────── Activity ─────────────

    /** Resultado do diálogo de permissão (thread principal). */
    static void onPermissionResult(Activity activity, String[] permissions, int[] results) {
        // Pedido cancelado (sem resposta): continua como "nunca pedida".
        if (results.length == 0) return;
        boolean granted = results.length > 0 && results[0] == PackageManager.PERMISSION_GRANTED;
        // Negada sem justificativa disponível = "não perguntar de novo" (ou bloqueada pela política).
        boolean blocked = !granted && permissions.length > 0
                && !activity.shouldShowRequestPermissionRationale(permissions[0]);
        prefs(activity).edit().putBoolean(PREF_ASKED, true).putBoolean(PREF_BLOCKED, blocked).apply();
        refreshAccess();
    }

    /** Volta para o app (pode ter vindo dos Ajustes com a permissão concedida). */
    static void onResume() {
        refreshAccess();
    }

    // ───────────── interno ─────────────

    private static native void nativeEvent(int event);

    private static void send(int event) {
        try {
            nativeEvent(event);
        } catch (UnsatisfiedLinkError e) {
            Log.w(TAG, "libaurora não carregada", e);
        }
    }

    /** Thread principal: avisa o Rust se a permissão mudou e liga/desliga o observador. */
    private static void refreshAccess() {
        if (sApp == null) return;
        int access = accessState();
        if (access == ACCESS_GRANTED) {
            prefs(sApp).edit().putBoolean(PREF_BLOCKED, false).apply();
            registerObserver();
        }
        if (access != sLastAccess) {
            sLastAccess = access;
            send(EVENT_ACCESS);
        }
    }

    private static void registerObserver() {
        if (sObserver != null) return;
        sObserver = new ContentObserver(main()) {
            @Override
            public void onChange(boolean selfChange) {
                send(EVENT_CHANGED);
            }
        };
        sApp.getContentResolver().registerContentObserver(
                MediaStore.Audio.Media.EXTERNAL_CONTENT_URI, true, sObserver);
        Log.i(TAG, "observando o MediaStore");
    }

    private static Uri itemFor(String path) {
        Context app = sApp;
        if (app == null || path == null) return null;
        Uri uri = MediaStore.Audio.Media.EXTERNAL_CONTENT_URI;
        ContentResolver resolver = app.getContentResolver();
        try (Cursor c = resolver.query(uri, new String[] {MediaStore.Audio.Media._ID},
                MediaStore.Audio.Media.DATA + " = ?", new String[] {path}, null)) {
            if (c != null && c.moveToFirst()) return ContentUris.withAppendedId(uri, c.getLong(0));
        } catch (RuntimeException e) {
            Log.w(TAG, "falha ao procurar " + path, e);
        }
        return null;
    }

    /** Android 9 e anteriores não têm RELATIVE_PATH: deriva do caminho ("Music/Álbum/"). */
    private static String relativePath(String data, String root) {
        if (!data.startsWith(root)) return null;
        String rest = data.substring(root.length());
        int slash = rest.lastIndexOf('/');
        return slash >= 0 ? rest.substring(0, slash + 1) : "";
    }

    private static String clean(String v) {
        return v.indexOf(FIELD) >= 0 || v.indexOf(ROW) >= 0 ? v.replace(FIELD, ' ').replace(ROW, ' ') : v;
    }

    static String permission() {
        return Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU
                ? Manifest.permission.READ_MEDIA_AUDIO
                : Manifest.permission.READ_EXTERNAL_STORAGE;
    }

    private static SharedPreferences prefs(Context context) {
        return context.getSharedPreferences(PREFS, Context.MODE_PRIVATE);
    }

    private static Handler main() {
        return MAIN;
    }
}
