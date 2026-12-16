package dev.aurora.player;

import android.Manifest;
import android.content.pm.PackageManager;
import android.os.Build;

import dev.gpui.mobile.GpuiActivity;

import java.lang.ref.WeakReference;

/**
 * Activity do Aurora: a NativeActivity do gpui-mobile com dois ajustes de player de música.
 *
 * - "Voltar" sem nada para fechar no app manda a tarefa para o fundo em vez de destruir a
 *   Activity (o gpui-mobile encerra o app Rust junto com ela, o que pararia a música).
 * - Pede a permissão de notificações (Android 13+) na primeira reprodução.
 * - Repassa o resultado do pedido de acesso às músicas e a volta ao app para a
 *   {@link AuroraLibrary} (o pedido em si parte da tela de boas-vindas, no Rust).
 * - Ao ser destruída (ex.: removida dos recentes), encerra o serviço de mídia.
 */
public class AuroraActivity extends GpuiActivity {
    private static WeakReference<AuroraActivity> sResumed = new WeakReference<>(null);
    private static boolean sAskedNotifications;

    @Override
    protected void onResume() {
        super.onResume();
        sResumed = new WeakReference<>(this);
        AuroraLibrary.onResume();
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

    @Override
    protected void onPause() {
        if (sResumed.get() == this) sResumed = new WeakReference<>(null);
        super.onPause();
    }

    @Override
    protected void onDestroy() {
        // Destruir a Activity encerra o motor Rust (e o processo, ver android/src/lib.rs):
        // para o serviço antes, senão o sistema o recria sozinho depois da morte do processo.
        AuroraMedia.shutdown();
        super.onDestroy();
    }

    @Override
    @SuppressWarnings("deprecation")
    public void onBackPressed() {
        moveTaskToBack(true);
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
}
