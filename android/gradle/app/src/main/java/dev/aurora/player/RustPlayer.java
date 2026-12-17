package dev.aurora.player;

import android.os.Looper;

import androidx.annotation.NonNull;
import androidx.media3.common.MediaItem;
import androidx.media3.common.MediaMetadata;
import androidx.media3.common.Player;
import androidx.media3.common.SimpleBasePlayer;
import androidx.media3.common.util.UnstableApi;

import com.google.common.collect.ImmutableList;
import com.google.common.util.concurrent.Futures;
import com.google.common.util.concurrent.ListenableFuture;

/**
 * "Player" da media3 que só espelha o motor do Aurora: o estado vem de
 * {@link AuroraMedia#snapshot} e os comandos viram {@code nativeCommand}. A fila fica no Rust,
 * por isso a playlist da sessão tem só a faixa atual e próxima/anterior são repassadas ao Rust
 * (ver {@link AuroraPlaybackService}).
 */
@UnstableApi
final class RustPlayer extends SimpleBasePlayer {
    static final Commands COMMANDS = new Commands.Builder()
            .addAll(
                    COMMAND_PLAY_PAUSE,
                    COMMAND_STOP,
                    COMMAND_SEEK_IN_CURRENT_MEDIA_ITEM,
                    COMMAND_SEEK_TO_PREVIOUS,
                    COMMAND_SEEK_TO_PREVIOUS_MEDIA_ITEM,
                    COMMAND_SEEK_TO_NEXT,
                    COMMAND_SEEK_TO_NEXT_MEDIA_ITEM,
                    COMMAND_GET_CURRENT_MEDIA_ITEM,
                    COMMAND_GET_TIMELINE,
                    COMMAND_GET_METADATA,
                    COMMAND_RELEASE)
            .build();

    RustPlayer() {
        super(Looper.getMainLooper());
    }

    /** O Rust publicou um estado novo. */
    void refresh() {
        invalidateState();
    }

    @NonNull
    @Override
    protected State getState() {
        AuroraMedia.Snapshot s = AuroraMedia.snapshot;
        State.Builder state = new State.Builder().setAvailableCommands(COMMANDS);
        if (s.state == AuroraMedia.STATE_STOPPED || s.trackSerial == 0) {
            return state.setPlaybackState(STATE_IDLE).build();
        }
        MediaMetadata metadata = new MediaMetadata.Builder()
                .setTitle(s.title)
                .setArtist(s.artist)
                .setAlbumTitle(s.album)
                .setArtworkData(s.artworkData, s.artworkData != null ? MediaMetadata.PICTURE_TYPE_FRONT_COVER : null)
                .setDurationMs(s.durationMs > 0 ? s.durationMs : null)
                .build();
        MediaItem item = new MediaItem.Builder()
                .setMediaId("aurora-" + s.trackSerial)
                .setMediaMetadata(metadata)
                .build();
        MediaItemData data = new MediaItemData.Builder(s.trackSerial)
                .setMediaItem(item)
                .setDurationUs(s.durationMs > 0 ? s.durationMs * 1000 : androidx.media3.common.C.TIME_UNSET)
                .setIsSeekable(s.durationMs > 0)
                .build();
        boolean playing = s.state == AuroraMedia.STATE_PLAYING;
        return state
                .setPlaylist(ImmutableList.of(data))
                .setCurrentMediaItemIndex(0)
                .setPlaybackState(STATE_READY)
                .setPlayWhenReady(playing, PLAY_WHEN_READY_CHANGE_REASON_USER_REQUEST)
                .setContentPositionMs(playing
                        ? PositionSupplier.getExtrapolating(s.currentPositionMs(), 1f)
                        : PositionSupplier.getConstant(s.positionMs))
                .build();
    }

    @NonNull
    @Override
    protected ListenableFuture<?> handleSetPlayWhenReady(boolean playWhenReady) {
        AuroraMedia.send(playWhenReady ? AuroraMedia.CMD_PLAY : AuroraMedia.CMD_PAUSE, 0);
        AuroraMedia.optimisticState(playWhenReady ? AuroraMedia.STATE_PLAYING : AuroraMedia.STATE_PAUSED);
        return Futures.immediateVoidFuture();
    }

    @NonNull
    @Override
    protected ListenableFuture<?> handleSeek(int mediaItemIndex, long positionMs, @Player.Command int seekCommand) {
        switch (seekCommand) {
            case COMMAND_SEEK_TO_NEXT:
            case COMMAND_SEEK_TO_NEXT_MEDIA_ITEM:
                AuroraMedia.send(AuroraMedia.CMD_NEXT, 0);
                break;
            case COMMAND_SEEK_TO_PREVIOUS:
            case COMMAND_SEEK_TO_PREVIOUS_MEDIA_ITEM:
                AuroraMedia.send(AuroraMedia.CMD_PREVIOUS, 0);
                break;
            default:
                AuroraMedia.send(AuroraMedia.CMD_SEEK_TO, positionMs);
                AuroraMedia.optimisticPosition(positionMs);
                break;
        }
        return Futures.immediateVoidFuture();
    }

    @NonNull
    @Override
    protected ListenableFuture<?> handleStop() {
        AuroraMedia.send(AuroraMedia.CMD_STOP, 0);
        return Futures.immediateVoidFuture();
    }

    @NonNull
    @Override
    protected ListenableFuture<?> handleRelease() {
        return Futures.immediateVoidFuture();
    }
}
