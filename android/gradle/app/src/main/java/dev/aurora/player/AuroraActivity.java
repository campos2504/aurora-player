package dev.aurora.player;

import android.Manifest;
import android.app.Activity;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.graphics.Color;
import android.media.AudioManager;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.util.Log;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.SurfaceHolder;
import android.view.SurfaceView;
import android.view.View;
import android.view.WindowManager;
import android.view.accessibility.AccessibilityManager;

import androidx.core.graphics.Insets;
import androidx.core.splashscreen.SplashScreen;
import androidx.core.view.ViewCompat;
import androidx.core.view.WindowCompat;
import androidx.core.view.WindowInsetsCompat;
import androidx.core.view.WindowInsetsControllerCompat;

import java.lang.ref.WeakReference;

/**
 * A tela do Aurora: uma Activity comum com uma {@link SurfaceView}, ligada à entrada
 * "host-driven" do gpui-mobile (ver android/src/lib.rs).
 *
 * O app Rust (gpui, biblioteca, fila, motor de áudio) vive numa thread do processo e não
 * depende desta Activity: destruí-la (ex.: tirar o app dos recentes) só devolve a superfície, e
 * a música segue com o {@link AuroraPlaybackService}. Uma Activity nova (inicializador,
 * notificação) entrega outra superfície à mesma janela, com o estado intacto.
 *
 * Também:
 * - "Voltar" sem nada para fechar no app manda a tarefa para o fundo (decidido no Rust, que
 *   chama {@link #moveToBack}).
 * - Pede a permissão de notificações (Android 13+) na primeira reprodução.
 * - Repassa o resultado do pedido de acesso às músicas e a volta ao app para a
 *   {@link AuroraLibrary}.
 * - A última Activity fechada sem reprodução em andamento encerra o processo
 *   ({@link AuroraMedia#quitProcess}).
 */
public class AuroraActivity extends Activity implements SurfaceHolder.Callback {
    private static final String TAG = "AuroraActivity";

    static {
        System.loadLibrary("aurora");
    }

    private static WeakReference<AuroraActivity> sResumed = new WeakReference<>(null);
    private static boolean sAskedNotifications;
    /** Activities vivas (thread principal): 0 quando o app roda só com o serviço. */
    private static int sLive;

    private SurfaceView mSurface;
    private AuroraInput mInput;

    private final AccessibilityManager.AccessibilityStateChangeListener mA11yListener =
            AuroraActivity::nativeA11yClients;

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        SplashScreen splash = SplashScreen.installSplashScreen(this);
        splash.setKeepOnScreenCondition(() -> !nativeIsReady());
        setVolumeControlStream(AudioManager.STREAM_MUSIC);
        super.onCreate(savedInstanceState);
        sLive++;

        edgeToEdge();
        // A splash da androidx reaplica as barras do tema ao sair: volta a desenhar atrás delas.
        splash.setOnExitAnimationListener(view -> {
            view.remove();
            edgeToEdge();
        });

        mSurface = new SurfaceView(this);
        mSurface.getHolder().addCallback(this);
        mSurface.setOnTouchListener((v, event) -> onSurfaceTouch(event));
        ViewCompat.setOnApplyWindowInsetsListener(mSurface, (v, insets) -> {
            Insets safe = insets.getInsets(
                    WindowInsetsCompat.Type.systemBars() | WindowInsetsCompat.Type.displayCutout());
            nativeInsets(safe.left, safe.top, safe.right, safe.bottom);
            Log.d(TAG, "áreas seguras " + safe);
            return insets;
        });
        setContentView(mSurface);

        nativeCreate(this, getFilesDir().getAbsolutePath());

        AccessibilityManager a11y = (AccessibilityManager) getSystemService(ACCESSIBILITY_SERVICE);
        if (a11y != null) a11y.addAccessibilityStateChangeListener(mA11yListener);
    }

    /** A interface desenha atrás das barras do sistema e respeita as áreas seguras. */
    private void edgeToEdge() {
        WindowCompat.setDecorFitsSystemWindows(getWindow(), false);
        // O tema (Theme.NoTitleBar) não pinta o fundo das barras: sem isto ele fica preto.
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_DRAWS_SYSTEM_BAR_BACKGROUNDS);
        getWindow().setStatusBarColor(Color.TRANSPARENT);
        getWindow().setNavigationBarColor(Color.TRANSPARENT);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            WindowManager.LayoutParams attrs = getWindow().getAttributes();
            attrs.layoutInDisplayCutoutMode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES;
            getWindow().setAttributes(attrs);
        }
        WindowInsetsControllerCompat bars =
                WindowCompat.getInsetsController(getWindow(), getWindow().getDecorView());
        bars.setAppearanceLightStatusBars(false);
        bars.setAppearanceLightNavigationBars(false);
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        setIntent(intent);
    }

    @Override
    protected void onResume() {
        super.onResume();
        sResumed = new WeakReference<>(this);
        nativeResumed(true);
        AuroraLibrary.onResume();
    }

    @Override
    protected void onPause() {
        if (sResumed.get() == this) sResumed = new WeakReference<>(null);
        nativeResumed(false);
        super.onPause();
    }

    @Override
    protected void onDestroy() {
        AccessibilityManager a11y = (AccessibilityManager) getSystemService(ACCESSIBILITY_SERVICE);
        if (a11y != null) a11y.removeAccessibilityStateChangeListener(mA11yListener);
        sLive--;
        boolean last = sLive == 0 && isFinishing();
        Log.i(TAG, "destruída (finishing=" + isFinishing() + ", restantes=" + sLive + ")");
        super.onDestroy();
        // A superfície já foi devolvida (surfaceDestroyed); o app Rust segue vivo.
        if (last) AuroraMedia.onUiGone();
    }

    @Override
    public void onRequestPermissionsResult(int requestCode, String[] permissions, int[] grantResults) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults);
        if (requestCode == AuroraLibrary.REQUEST_CODE) {
            AuroraLibrary.onPermissionResult(this, permissions, grantResults);
        }
    }

    /** A Activity em primeiro plano, se houver. */
    static AuroraActivity resumed() {
        return sResumed.get();
    }

    /** Há alguma Activity (tela) viva? Thread principal. */
    static boolean hasUi() {
        return sLive > 0;
    }

    // ───────────── superfície e entrada ─────────────

    @Override
    public void surfaceCreated(SurfaceHolder holder) {
        nativeSurfaceChanged(holder.getSurface(), getResources().getDisplayMetrics().density);
    }

    @Override
    public void surfaceChanged(SurfaceHolder holder, int format, int width, int height) {
        nativeSurfaceChanged(holder.getSurface(), getResources().getDisplayMetrics().density);
    }

    @Override
    public void surfaceDestroyed(SurfaceHolder holder) {
        // Bloqueia até o gpui largar a superfície.
        nativeSurfaceDestroyed();
    }

    private boolean onSurfaceTouch(MotionEvent event) {
        int count = event.getPointerCount();
        float[] points = new float[count * 3];
        for (int i = 0; i < count; i++) {
            points[i * 3] = event.getPointerId(i);
            points[i * 3 + 1] = event.getX(i);
            points[i * 3 + 2] = event.getY(i);
        }
        return nativeTouch(event.getActionMasked(), event.getActionIndex(), points);
    }

    @Override
    public boolean dispatchKeyEvent(KeyEvent event) {
        int code = event.getKeyCode();
        if (isSystemKey(code)) return super.dispatchKeyEvent(event);
        // Com o campo do teclado em foco, teclas físicas editam o campo (que repassa o texto).
        if (mInput != null && mInput.hasFocus() && code != KeyEvent.KEYCODE_BACK) {
            return super.dispatchKeyEvent(event);
        }
        int action = event.getAction();
        if (action == KeyEvent.ACTION_DOWN || action == KeyEvent.ACTION_UP) {
            nativeKey(code, action, event.getMetaState());
        }
        return true;
    }

    private static boolean isSystemKey(int code) {
        switch (code) {
            case KeyEvent.KEYCODE_VOLUME_UP:
            case KeyEvent.KEYCODE_VOLUME_DOWN:
            case KeyEvent.KEYCODE_VOLUME_MUTE:
            case KeyEvent.KEYCODE_MEDIA_PLAY:
            case KeyEvent.KEYCODE_MEDIA_PAUSE:
            case KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE:
            case KeyEvent.KEYCODE_MEDIA_NEXT:
            case KeyEvent.KEYCODE_MEDIA_PREVIOUS:
            case KeyEvent.KEYCODE_MEDIA_STOP:
            case KeyEvent.KEYCODE_HEADSETHOOK:
            case KeyEvent.KEYCODE_POWER:
                return true;
            default:
                return false;
        }
    }

    // ───────────── chamados pelo Rust (gpui-mobile e Aurora) ─────────────

    public void gpuiShowKeyboard(int keyboardType, long session) {
        runOnUiThread(() -> mInput = AuroraInput.show(this, mInput, keyboardType, session));
    }

    public void gpuiHideKeyboard(long session) {
        runOnUiThread(() -> {
            if (mInput != null) mInput.hide(session);
        });
    }

    public void gpuiResetComposition(long session) {
        runOnUiThread(() -> {
            if (mInput != null) mInput.resetComposition(session);
        });
    }

    /** A view onde a árvore de acessibilidade do gpui (AccessKit) é pendurada. */
    public View gpuiA11yHost() {
        return mSurface;
    }

    /** "Voltar" que o app não tratou: manda a tarefa para o fundo (a música continua). */
    public static void moveToBack() {
        new Handler(Looper.getMainLooper()).post(() -> {
            AuroraActivity activity = sResumed.get();
            if (activity != null) activity.moveTaskToBack(true);
        });
    }

    /** Chamado na thread principal quando a reprodução começa. */
    static void requestNotificationPermissionOnce() {
        if (sAskedNotifications || Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) return;
        AuroraActivity activity = sResumed.get();
        if (activity == null) return;
        sAskedNotifications = true;
        if (activity.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS)
                != PackageManager.PERMISSION_GRANTED) {
            activity.requestPermissions(new String[] {Manifest.permission.POST_NOTIFICATIONS}, 1);
        }
    }

    private static native void nativeCreate(Activity activity, String filesDir);

    private static native void nativeSurfaceChanged(Object surface, float density);

    private static native void nativeSurfaceDestroyed();

    private static native void nativeResumed(boolean resumed);

    private static native boolean nativeTouch(int action, int actionIndex, float[] points);

    private static native void nativeKey(int keyCode, int action, int metaState);

    private static native void nativeInsets(int left, int top, int right, int bottom);

    private static native boolean nativeIsReady();

    private static native void nativeA11yClients(boolean connected);
}
