# Aurora no Android

`android/build.sh --release [--install]` compila a `libaurora.so` (cargo-ndk) e gera o APK (Gradle).
A UI é o gpui-mobile (NativeActivity); o código Java do Aurora fica em
`gradle/app/src/main/java/dev/aurora/player/`.

## Reprodução em segundo plano e controles do sistema

O motor de áudio (Rust) roda no processo do app; o lado Java só mantém o processo vivo e fala
com o sistema.

- `src/media/android.rs` (crate principal): backend Android do `SystemMedia`, a mesma API do
  souvlaki no desktop. Rust → Java em uma thread própria (`aurora-media`), Java → Rust por
  `AuroraMedia.nativeCommand`, que só põe o comando num canal lido pelo tick da UI.
- `AuroraMedia`: ponte JNI; guarda o estado publicado pelo Rust (thread principal) e inicia o
  serviço na primeira reprodução.
- `AuroraPlaybackService`: `MediaSessionService` da media3 (serviço em primeiro plano do tipo
  `mediaPlayback`). Notificação, tela de bloqueio, fones/Bluetooth e entrar/sair do primeiro
  plano ficam com a media3.
- `RustPlayer`: `SimpleBasePlayer` que espelha o motor (a playlist da sessão tem só a faixa
  atual; próxima/anterior vão para a fila do Rust).
- `PlaybackGuard`: foco de áudio (pausa em chamadas e outros players, retoma depois de perdas
  temporárias, abaixa o volume quando outro app fala por cima), pausa ao desconectar o fone e
  wake lock parcial enquanto toca.
- `AuroraActivity`: "Voltar" na raiz manda o app para o fundo (a música continua); pede a
  permissão de notificações (Android 13+) na primeira reprodução.

Remover o app dos recentes destrói a Activity, e o gpui-mobile encerra o app Rust junto com
ela: o serviço é parado e o processo termina (a música para). Continuar tocando nesse caso
exige que o gpui-mobile sobreviva à destruição da Activity.
