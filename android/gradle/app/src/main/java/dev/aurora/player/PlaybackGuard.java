package dev.aurora.player;

import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.media.AudioAttributes;
import android.media.AudioFocusRequest;
import android.media.AudioManager;
import android.os.Handler;
import android.os.PowerManager;
import android.util.Log;

import androidx.core.content.ContextCompat;

/**
 * Regras de convivência da reprodução com o sistema (thread principal):
 * foco de áudio (pausa em chamadas/outros players e retoma depois de perdas temporárias;
 * abaixa o volume quando outro app fala por cima), pausa ao desconectar o fone
 * ("becoming noisy") e wake lock parcial enquanto toca.
 */
final class PlaybackGuard implements AudioManager.OnAudioFocusChangeListener {
    private static final String TAG = "AuroraFocus";

    private final Context mContext;
    private final AudioManager mAudio;
    private final AudioFocusRequest mFocusRequest;
    private final PowerManager.WakeLock mWakeLock;

    private int mState = AuroraMedia.STATE_STOPPED;
    private boolean mHasFocus;
    /** Pausamos por perda temporária de foco (ex.: chamada): retoma quando o foco voltar. */
    private boolean mResumeOnGain;
    private boolean mNoisyRegistered;
    private boolean mDucked;

    private final BroadcastReceiver mNoisyReceiver = new BroadcastReceiver() {
        @Override
        public void onReceive(Context context, Intent intent) {
            if (AudioManager.ACTION_AUDIO_BECOMING_NOISY.equals(intent.getAction())) {
                Log.i(TAG, "fone desconectado: pausando");
                pause();
            }
        }
    };

    PlaybackGuard(Context context, Handler main) {
        mContext = context;
        mAudio = (AudioManager) context.getSystemService(Context.AUDIO_SERVICE);
        AudioAttributes attributes = new AudioAttributes.Builder()
                .setUsage(AudioAttributes.USAGE_MEDIA)
                .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC)
                .build();
        mFocusRequest = new AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN)
                .setAudioAttributes(attributes)
                .setWillPauseWhenDucked(false)
                .setOnAudioFocusChangeListener(this, main)
                .build();
        PowerManager power = (PowerManager) context.getSystemService(Context.POWER_SERVICE);
        mWakeLock = power.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "aurora:playback");
        mWakeLock.setReferenceCounted(false);
    }

    void onStateChanged(int state) {
        int previous = mState;
        mState = state;
        if (state == AuroraMedia.STATE_PLAYING) {
            mResumeOnGain = false;
            if (!mHasFocus) {
                int result = mAudio.requestAudioFocus(mFocusRequest);
                mHasFocus = result == AudioManager.AUDIOFOCUS_REQUEST_GRANTED;
                Log.i(TAG, "pedido de foco: " + (mHasFocus ? "concedido" : "negado"));
                if (!mHasFocus) {
                    pause();
                    return;
                }
            }
            if (!mNoisyRegistered) {
                ContextCompat.registerReceiver(mContext, mNoisyReceiver,
                        new IntentFilter(AudioManager.ACTION_AUDIO_BECOMING_NOISY),
                        ContextCompat.RECEIVER_NOT_EXPORTED);
                mNoisyRegistered = true;
            }
            mWakeLock.acquire();
        } else if (previous != state) {
            if (mNoisyRegistered) {
                mContext.unregisterReceiver(mNoisyReceiver);
                mNoisyRegistered = false;
            }
            if (mWakeLock.isHeld()) mWakeLock.release();
            if (state == AuroraMedia.STATE_STOPPED) abandonFocus();
        }
    }

    @Override
    public void onAudioFocusChange(int change) {
        Log.i(TAG, "foco: " + change);
        switch (change) {
            case AudioManager.AUDIOFOCUS_GAIN:
                mHasFocus = true;
                setDucked(false);
                if (mResumeOnGain) {
                    mResumeOnGain = false;
                    AuroraMedia.send(AuroraMedia.CMD_PLAY, 0);
                }
                break;
            case AudioManager.AUDIOFOCUS_LOSS_TRANSIENT:
                mHasFocus = false;
                if (mState == AuroraMedia.STATE_PLAYING) {
                    pause();
                    mResumeOnGain = true;
                }
                break;
            case AudioManager.AUDIOFOCUS_LOSS:
                mResumeOnGain = false;
                abandonFocus();
                if (mState == AuroraMedia.STATE_PLAYING) pause();
                break;
            case AudioManager.AUDIOFOCUS_LOSS_TRANSIENT_CAN_DUCK:
                // O sistema só abaixa sozinho players que ele controla; o stream AAudio do
                // Rust recebe o aviso, então o motor abaixa o próprio ganho.
                setDucked(true);
                break;
            default:
                break;
        }
    }

    private void setDucked(boolean ducked) {
        if (mDucked == ducked) return;
        mDucked = ducked;
        AuroraMedia.send(AuroraMedia.CMD_DUCK, ducked ? 1 : 0);
    }

    private void pause() {
        AuroraMedia.send(AuroraMedia.CMD_PAUSE, 0);
    }

    private void abandonFocus() {
        mAudio.abandonAudioFocusRequest(mFocusRequest);
        mHasFocus = false;
        mResumeOnGain = false;
        setDucked(false);
    }
}
