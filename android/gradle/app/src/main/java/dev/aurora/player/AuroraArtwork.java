package dev.aurora.player;

import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.os.Handler;
import android.os.Looper;
import android.util.Log;

import java.io.ByteArrayOutputStream;
import java.io.File;
import java.util.LinkedHashMap;
import java.util.Map;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

/**
 * Capa da faixa para a MediaSession, como bytes (JPEG de até {@link #MAX_SIDE} px).
 *
 * As capas do Aurora ficam no armazenamento privado do app: um {@code file://} na sessão só
 * abre dentro do processo, e a interface do sistema (notificação, tela de bloqueio), relógios e
 * carros não têm acesso. Com os bytes no {@code MediaMetadata.artworkData}, a media3 decodifica
 * a imagem no processo do app e entrega o bitmap à sessão do sistema, sem URI nem permissão.
 *
 * Reduzir e recomprimir custa alguns ms, por isso roda numa thread própria e o resultado fica
 * num cache pequeno (troca de faixa e voltar à anterior não repetem o trabalho).
 */
final class AuroraArtwork {
    private static final String TAG = "AuroraArtwork";
    static final int MAX_SIDE = 512;
    private static final int CACHE_ENTRIES = 8;

    /** Callback na thread principal; {@code bytes} é null se a imagem não pôde ser lida. */
    interface Callback {
        void onArtwork(String path, byte[] bytes);
    }

    private static final ExecutorService WORKER = Executors.newSingleThreadExecutor(r -> {
        Thread t = new Thread(r, "aurora-artwork");
        t.setPriority(Thread.MIN_PRIORITY);
        return t;
    });
    private static final Handler MAIN = new Handler(Looper.getMainLooper());

    /** Chave: caminho + data + tamanho (a mesma capa regravada vira outra entrada). */
    private static final Map<String, byte[]> CACHE = new LinkedHashMap<String, byte[]>(16, 0.75f, true) {
        @Override
        protected boolean removeEldestEntry(Map.Entry<String, byte[]> eldest) {
            return size() > CACHE_ENTRIES;
        }
    };

    private AuroraArtwork() {}

    /** Thread principal: a capa já pronta, ou null (e então {@link #load} a prepara). */
    static byte[] cached(String path) {
        synchronized (CACHE) {
            return CACHE.get(key(new File(path)));
        }
    }

    /** Prepara a capa em segundo plano e chama {@code callback} na thread principal. */
    static void load(String path, Callback callback) {
        WORKER.execute(() -> {
            byte[] bytes = encode(path);
            MAIN.post(() -> callback.onArtwork(path, bytes));
        });
    }

    private static byte[] encode(String path) {
        File file = new File(path);
        String key = key(file);
        synchronized (CACHE) {
            byte[] hit = CACHE.get(key);
            if (hit != null) return hit;
        }
        try {
            BitmapFactory.Options bounds = new BitmapFactory.Options();
            bounds.inJustDecodeBounds = true;
            BitmapFactory.decodeFile(path, bounds);
            if (bounds.outWidth <= 0 || bounds.outHeight <= 0) return null;
            BitmapFactory.Options options = new BitmapFactory.Options();
            options.inSampleSize = 1;
            int side = Math.max(bounds.outWidth, bounds.outHeight);
            while (side / (options.inSampleSize * 2) >= MAX_SIDE) options.inSampleSize *= 2;
            Bitmap bitmap = BitmapFactory.decodeFile(path, options);
            if (bitmap == null) return null;
            int w = bitmap.getWidth();
            int h = bitmap.getHeight();
            if (Math.max(w, h) > MAX_SIDE) {
                float scale = (float) MAX_SIDE / Math.max(w, h);
                Bitmap scaled = Bitmap.createScaledBitmap(
                        bitmap, Math.max(1, Math.round(w * scale)), Math.max(1, Math.round(h * scale)), true);
                if (scaled != bitmap) bitmap.recycle();
                bitmap = scaled;
            }
            ByteArrayOutputStream out = new ByteArrayOutputStream(64 * 1024);
            bitmap.compress(Bitmap.CompressFormat.JPEG, 90, out);
            bitmap.recycle();
            byte[] bytes = out.toByteArray();
            synchronized (CACHE) {
                CACHE.put(key, bytes);
            }
            return bytes;
        } catch (RuntimeException | OutOfMemoryError e) {
            Log.w(TAG, "não foi possível preparar a capa " + path, e);
            return null;
        }
    }

    private static String key(File file) {
        return file.getPath() + '|' + file.lastModified() + '|' + file.length();
    }
}
