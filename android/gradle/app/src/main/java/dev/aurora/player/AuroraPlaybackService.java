package dev.aurora.player;

import android.app.PendingIntent;
import android.content.Intent;
import android.util.Log;

import androidx.annotation.Nullable;
import androidx.media3.common.ForwardingPlayer;
import androidx.media3.common.Player;
import androidx.media3.common.util.UnstableApi;
import androidx.media3.session.DefaultMediaNotificationProvider;
import androidx.media3.session.MediaSession;
import androidx.media3.session.MediaSessionService;

/**
 * Serviço em primeiro plano (tipo mediaPlayback) que hospeda a MediaSession do Aurora.
 *
 * Não toca nada: o motor é o Rust, no mesmo processo. A media3 cuida da notificação de mídia,
 * da tela de bloqueio, dos botões de fone/Bluetooth e de entrar/sair do primeiro plano conforme
 * o player toca ou pausa.
 */
@UnstableApi
public final class AuroraPlaybackService extends MediaSessionService {
    private static final String TAG = "AuroraService";

    private static boolean sRunning;

    private RustPlayer mPlayer;
    private MediaSession mSession;

    /** O serviço (com a sessão) existe? Thread principal. */
    static boolean isRunning() {
        return sRunning;
    }

    @Override
    public void onCreate() {
        super.onCreate();
        if (!AuroraMedia.isAttached()) {
            // Processo recriado só para o serviço (sem o motor Rust): nada a controlar.
            Log.i(TAG, "sem o app em execução; encerrando");
            stopSelf();
            return;
        }
        DefaultMediaNotificationProvider notifications = new DefaultMediaNotificationProvider.Builder(this)
                .setChannelName(R.string.playback_channel)
                .build();
        notifications.setSmallIcon(R.drawable.ic_notification);
        setMediaNotificationProvider(notifications);
        mPlayer = new RustPlayer();
        // Tocar na notificação abre a tela como o inicializador: traz a tarefa existente para a
        // frente (singleTask) ou, sem tarefa (app tirado dos recentes), cria uma Activity nova,
        // que se liga ao app Rust que continua tocando.
        Intent open = new Intent(this, AuroraActivity.class)
                .setAction(Intent.ACTION_MAIN)
                .addCategory(Intent.CATEGORY_LAUNCHER)
                .setFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_SINGLE_TOP);
        PendingIntent sessionActivity = PendingIntent.getActivity(
                this, 0, open, PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        mSession = new MediaSession.Builder(this, new QueuePlayer(mPlayer))
                .setId("aurora")
                .setSessionActivity(sessionActivity)
                .build();
        // Ninguém se conecta por bind (o serviço é iniciado pela ponte): registra a sessão
        // para a media3 publicar a notificação e gerenciar o primeiro plano.
        addSession(mSession);
        AuroraMedia.attachPlayer(mPlayer);
        sRunning = true;
        Log.i(TAG, "sessão criada");
    }

    @Nullable
    @Override
    public MediaSession onGetSession(MediaSession.ControllerInfo controllerInfo) {
        return mSession;
    }

    /**
     * App removido dos recentes. O motor Rust não depende da Activity: tocando, a música
     * continua (com a notificação e a tela de bloqueio); pausado, o processo encerra.
     */
    @Override
    public void onTaskRemoved(@Nullable Intent rootIntent) {
        if (AuroraMedia.isPlaying()) {
            Log.i(TAG, "tarefa removida: a reprodução continua");
        } else {
            Log.i(TAG, "tarefa removida sem reprodução: encerrando");
            AuroraMedia.quitProcess();
        }
    }

    @Override
    public void onDestroy() {
        if (mSession != null) {
            AuroraMedia.detachPlayer(mPlayer);
            mSession.release();
            mPlayer.release();
            mSession = null;
        }
        boolean wasRunning = sRunning;
        sRunning = false;
        Log.i(TAG, "serviço encerrado");
        super.onDestroy();
        if (wasRunning) AuroraMedia.onServiceDestroyed();
    }

    /**
     * A sessão vê só a faixa atual; próxima/anterior estão sempre disponíveis e quem decide o
     * que tocar é a fila do Rust (o player base ignoraria o comando sem um item seguinte).
     */
    private static final class QueuePlayer extends ForwardingPlayer {
        QueuePlayer(Player player) {
            super(player);
        }

        @Override
        public boolean hasNextMediaItem() {
            return true;
        }

        @Override
        public boolean hasPreviousMediaItem() {
            return true;
        }

        @Override
        public void seekToNext() {
            AuroraMedia.send(AuroraMedia.CMD_NEXT, 0);
        }

        @Override
        public void seekToNextMediaItem() {
            AuroraMedia.send(AuroraMedia.CMD_NEXT, 0);
        }

        @Override
        public void seekToPrevious() {
            AuroraMedia.send(AuroraMedia.CMD_PREVIOUS, 0);
        }

        @Override
        public void seekToPreviousMediaItem() {
            AuroraMedia.send(AuroraMedia.CMD_PREVIOUS, 0);
        }
    }
}
