package dev.aurora.player;

import android.content.Context;
import android.content.Intent;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.util.Log;

/**
 * Ponte JNI entre o motor do Aurora (Rust, src/media/android.rs) e a MediaSession.
 *
 * Rust → Java: init/setMetadata/setPlayback/release chegam de uma thread nativa e só
 * enfileiram trabalho na thread principal; o estado abaixo é lido e escrito apenas nela.
 * Java → Rust: {@link #send} chama {@code nativeCommand}, que põe o comando num canal lido
 * pelo tick da UI (não bloqueia).
 */
public final class AuroraMedia {
    private static final String TAG = "AuroraMedia";

    // Mesmos códigos de src/media/android.rs.
    static final int STATE_STOPPED = 0;
    static final int STATE_PLAYING = 1;
    static final int STATE_PAUSED = 2;

    static final int CMD_PLAY = 0;
    static final int CMD_PAUSE = 1;
    static final int CMD_TOGGLE = 2;
    static final int CMD_NEXT = 3;
    static final int CMD_PREVIOUS = 4;
    static final int CMD_STOP = 5;
    static final int CMD_SEEK_TO = 6;
    static final int CMD_DUCK = 7;

    /** Estado publicado pelo Rust (thread principal). */
    static final class Snapshot {
        String title = "";
        String artist = "";
        String album = "";
        /** Arquivo da capa (armazenamento privado) e a versão reduzida em bytes, se já pronta. */
        String artworkPath;
        byte[] artworkData;
        long durationMs;
        /** Muda a cada faixa: identifica o item da sessão. */
        int trackSerial;
        int state = STATE_STOPPED;
        long positionMs;
        long positionAtMs = SystemClock.elapsedRealtime();

        long currentPositionMs() {
            if (state != STATE_PLAYING) return positionMs;
            long pos = positionMs + SystemClock.elapsedRealtime() - positionAtMs;
            return durationMs > 0 ? Math.min(pos, durationMs) : pos;
        }
    }

    static final Snapshot snapshot = new Snapshot();

    private static Context sApp;
    private static Handler sMain;
    private static volatile boolean sAttached;
    private static PlaybackGuard sGuard;
    private static RustPlayer sPlayer;

    private AuroraMedia() {}

    // ───────────── Rust → Java (thread nativa) ─────────────

    public static void init(Context context) {
        final Context app = context.getApplicationContext();
        final Handler main = new Handler(Looper.getMainLooper());
        main.post(() -> {
            sApp = app;
            sMain = main;
            sGuard = new PlaybackGuard(app, main);
            sAttached = true;
            Log.i(TAG, "ponte iniciada");
        });
    }

    public static void setMetadata(String title, String artist, String album, String cover, long durationMs) {
        post(() -> {
            Snapshot s = snapshot;
            s.title = title != null ? title : "";
            s.artist = artist != null ? artist : "";
            s.album = album != null ? album : "";
            s.artworkPath = cover;
            s.artworkData = cover != null ? AuroraArtwork.cached(cover) : null;
            s.durationMs = Math.max(0, durationMs);
            s.trackSerial++;
            changed();
            if (cover != null && s.artworkData == null) {
                AuroraArtwork.load(cover, AuroraMedia::artworkReady);
            }
        });
    }

    /** Thread principal: a capa reduzida ficou pronta (vale só se a faixa ainda for a mesma). */
    private static void artworkReady(String path, byte[] bytes) {
        Snapshot s = snapshot;
        if (bytes == null || !path.equals(s.artworkPath)) return;
        s.artworkData = bytes;
        changed();
    }

    public static void setPlayback(int state, long positionMs) {
        post(() -> {
            Snapshot s = snapshot;
            s.state = state;
            s.positionMs = Math.max(0, positionMs);
            s.positionAtMs = SystemClock.elapsedRealtime();
            sGuard.onStateChanged(state);
            if (state == STATE_PLAYING) AuroraActivity.requestNotificationPermissionOnce();
            changed();
        });
    }

    /** O app (lado Rust) está encerrando: some a sessão e o serviço. */
    public static void release() {
        post(AuroraMedia::shutdown);
    }

    /** Thread principal: encerra a sessão, o foco de áudio e o serviço. */
    static void shutdown() {
        if (!sAttached) return;
        sAttached = false;
        snapshot.state = STATE_STOPPED;
        sGuard.onStateChanged(STATE_STOPPED);
        if (sPlayer != null) sPlayer.refresh();
        sApp.stopService(new Intent(sApp, AuroraPlaybackService.class));
        Log.i(TAG, "ponte encerrada");
    }

    // ───────────── Java → Rust ─────────────

    static void send(int command, long arg) {
        if (!sAttached) return;
        try {
            nativeCommand(command, arg);
        } catch (UnsatisfiedLinkError e) {
            Log.w(TAG, "libaurora não carregada", e);
        }
    }

    private static native void nativeCommand(int command, long arg);

    // ───────────── uso interno (thread principal) ─────────────

    static boolean isAttached() {
        return sAttached;
    }

    static void attachPlayer(RustPlayer player) {
        sPlayer = player;
    }

    static void detachPlayer(RustPlayer player) {
        if (sPlayer == player) sPlayer = null;
    }

    /**
     * Aplica o comando ao estado antes de o Rust confirmar, para a notificação responder na
     * hora (o {@link RustPlayer} relê o estado quando o comando termina).
     */
    static void optimisticState(int state) {
        Snapshot s = snapshot;
        s.positionMs = s.currentPositionMs();
        s.positionAtMs = SystemClock.elapsedRealtime();
        s.state = state;
    }

    static void optimisticPosition(long positionMs) {
        snapshot.positionMs = Math.max(0, positionMs);
        snapshot.positionAtMs = SystemClock.elapsedRealtime();
    }

    private static void post(Runnable r) {
        Handler main = sMain;
        if (main != null) {
            main.post(r);
        } else {
            // `init` ainda não rodou na thread principal: entra na fila atrás dele.
            new Handler(Looper.getMainLooper()).post(r);
        }
    }

    private static void changed() {
        if (sPlayer != null) {
            sPlayer.refresh();
        } else if (sAttached && snapshot.state == STATE_PLAYING) {
            // A sessão vive no serviço; ele é criado na primeira reprodução (o app está em
            // primeiro plano nesse momento) e a media3 o promove a primeiro plano enquanto toca.
            try {
                sApp.startService(new Intent(sApp, AuroraPlaybackService.class));
            } catch (IllegalStateException e) {
                Log.w(TAG, "não foi possível iniciar o serviço em segundo plano", e);
            }
        }
    }
}
